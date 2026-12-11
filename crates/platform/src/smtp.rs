use std::{
    error::Error as _,
    fs::OpenOptions,
    io::{self, Read},
    net::IpAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use lettre::{
    Address, Message,
    message::{
        Mailbox, MultiPart, SinglePart,
        header::{ContentTransferEncoding, ContentType},
    },
    transport::smtp::{
        Error as SmtpError,
        authentication::{Credentials, Mechanism},
        client::{AsyncSmtpConnection, TlsParameters},
        extension::ClientId,
    },
};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::Serialize;
use sqlx::{Connection, PgConnection};
use tokio::time::timeout;
use uuid::Uuid;

use crate::{http::Runtime, mail_templates::Rendered, pg};

pub(crate) const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const QUIT_TIMEOUT: Duration = Duration::from_millis(100);
const PASSWORD_AAD: &[u8] = b"audiobook-platform:smtp-password:v1";

pub(crate) struct Key(aead::LessSafeKey);

impl Key {
    pub(crate) fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(path) = std::env::var_os("AB_SMTP_KEY_FILE") else {
            return Ok(None);
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| anyhow::anyhow!("could not open AB_SMTP_KEY_FILE"))?;
        let metadata = file
            .metadata()
            .map_err(|_| anyhow::anyhow!("could not inspect AB_SMTP_KEY_FILE"))?;
        anyhow::ensure!(
            metadata.is_file() && metadata.permissions().mode() & 0o037 == 0,
            "AB_SMTP_KEY_FILE must be a restricted regular file"
        );
        let mut contents = String::new();
        file.take(256)
            .read_to_string(&mut contents)
            .map_err(|_| anyhow::anyhow!("could not read AB_SMTP_KEY_FILE"))?;
        let invalid = || anyhow::anyhow!("AB_SMTP_KEY_FILE must contain a base64url 32-byte key");
        anyhow::ensure!(contents.len() < 256, "AB_SMTP_KEY_FILE is too large");
        let raw = URL_SAFE_NO_PAD
            .decode(contents.trim())
            .map_err(|_| invalid())?;
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &raw).map_err(|_| invalid())?;
        Ok(Some(Self(aead::LessSafeKey::new(key))))
    }

    pub(crate) fn seal(&self, password: &str) -> Result<Vec<u8>, pg::Error> {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| pg::Error::Entropy)?;
        let mut sealed = Vec::from(nonce);
        sealed.extend_from_slice(password.as_bytes());
        let tag = self
            .0
            .seal_in_place_separate_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(PASSWORD_AAD),
                &mut sealed[aead::NONCE_LEN..],
            )
            .map_err(|_| pg::Error::Entropy)?;
        sealed.extend_from_slice(tag.as_ref());
        Ok(sealed)
    }

    fn open(&self, mut sealed: Vec<u8>) -> Result<String, SendError> {
        let invalid = SendError::Permanent("smtp_key");
        let (nonce, ciphertext) = sealed
            .split_at_mut_checked(aead::NONCE_LEN)
            .ok_or(invalid)?;
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid)?;
        let password = self
            .0
            .open_in_place(nonce, aead::Aad::from(PASSWORD_AAD), ciphertext)
            .map_err(|_| invalid)?;
        String::from_utf8(password.to_vec()).map_err(|_| invalid)
    }
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Settings {
    pub(crate) enabled: bool,
    pub(crate) from_address: String,
    pub(crate) host: String,
    pub(crate) port: i32,
    pub(crate) security: String,
    pub(crate) auth: bool,
    pub(crate) username: String,
}

impl Settings {
    pub(crate) fn valid(&self) -> bool {
        (!self.enabled || (!self.from_address.is_empty() && !self.host.is_empty()))
            && (self.from_address.is_empty() || valid_address(&self.from_address))
            && (self.host.is_empty() || valid_host(&self.host))
            && (1..=65535).contains(&self.port)
            && matches!(self.security.as_str(), "tls" | "starttls")
            && self.username.len() <= 512
            && !self.username.chars().any(char::is_control)
    }
}

pub(crate) fn valid_address(value: &str) -> bool {
    address(value).is_some()
}

fn address(value: &str) -> Option<Address> {
    if value.len() > 254 || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    value.parse().ok()
}

fn valid_host(value: &str) -> bool {
    value.parse::<IpAddr>().is_ok()
        || (value.len() <= 253
            && value.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }))
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Status {
    #[serde(flatten)]
    #[sqlx(flatten)]
    settings: Settings,
    password_set: bool,
}

pub(crate) async fn status(conn: &mut PgConnection) -> Result<Status, pg::Error> {
    Ok(sqlx::query_as(
        "SELECT enabled,from_address,host,port,security,auth,username,
                password_ciphertext IS NOT NULL AS password_set
         FROM smtp_settings WHERE singleton",
    )
    .fetch_one(conn)
    .await?)
}

pub(crate) async fn update(
    conn: &mut PgConnection,
    settings: Settings,
    keep_password: bool,
    ciphertext: Option<Vec<u8>>,
) -> Result<Option<Status>, pg::Error> {
    Ok(sqlx::query_as(
        "UPDATE smtp_settings
         SET enabled=$1,from_address=$2,host=$3,port=$4,security=$5,auth=$6,username=$7,
             password_ciphertext=CASE WHEN $8 THEN password_ciphertext ELSE $9 END
         WHERE singleton AND (NOT $1 OR NOT $6 OR CASE WHEN $8 THEN password_ciphertext ELSE $9 END IS NOT NULL)
         RETURNING enabled,from_address,host,port,security,auth,username,
                   password_ciphertext IS NOT NULL AS password_set",
    )
    .bind(settings.enabled)
    .bind(settings.from_address)
    .bind(settings.host)
    .bind(settings.port)
    .bind(settings.security)
    .bind(settings.auth)
    .bind(settings.username)
    .bind(keep_password)
    .bind(ciphertext)
    .fetch_optional(conn).await?)
}

#[derive(sqlx::FromRow)]
struct DeliverySettings {
    #[sqlx(flatten)]
    settings: Settings,
    password_ciphertext: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SendError {
    Disabled,
    Transient(&'static str),
    Permanent(&'static str),
}

pub(crate) async fn send(
    runtime: &Runtime,
    to: &str,
    mail: Rendered,
    message_id: Uuid,
    lease: Option<Uuid>,
) -> Result<(), SendError> {
    let delivery: DeliverySettings = {
        let mut conn = runtime
            .pg()
            .acquire()
            .await
            .map_err(|_| SendError::Transient("smtp_settings"))?;
        sqlx::query_as(
            "SELECT enabled,from_address,host,port,security,auth,username,password_ciphertext
             FROM smtp_settings WHERE singleton",
        )
        .fetch_one(&mut *conn)
        .await
        .map_err(|_| SendError::Transient("smtp_settings"))?
    };
    if !delivery.settings.enabled {
        return Err(SendError::Disabled);
    }
    let settings = delivery.settings;
    let from = address(&settings.from_address).ok_or(SendError::Permanent("smtp_configuration"))?;
    let to = address(to).ok_or(SendError::Permanent("smtp_recipient"))?;
    if mail.subject.contains(['\r', '\n', '\0']) {
        return Err(SendError::Permanent("smtp_message"));
    }
    let header_id = format!("<{message_id}@{}>", from.domain());
    let message = Message::builder()
        .from(Mailbox::new(None, from))
        .to(Mailbox::new(None, to))
        .subject(mail.subject)
        .message_id(Some(header_id))
        .multipart(
            MultiPart::alternative()
                .singlepart(
                    SinglePart::builder()
                        .header(ContentType::TEXT_PLAIN)
                        .header(ContentTransferEncoding::Base64)
                        .body(mail.plain),
                )
                .singlepart(
                    SinglePart::builder()
                        .header(ContentType::TEXT_HTML)
                        .header(ContentTransferEncoding::Base64)
                        .body(mail.html),
                ),
        )
        .map_err(|_| SendError::Permanent("smtp_message"))?;

    let credentials = if settings.auth {
        let key = runtime.smtp_key().ok_or(SendError::Permanent("smtp_key"))?;
        let sealed = delivery
            .password_ciphertext
            .ok_or(SendError::Permanent("smtp_configuration"))?;
        let username = if settings.username.is_empty() {
            &settings.from_address
        } else {
            &settings.username
        };
        Some(Credentials::new(username.clone(), key.open(sealed)?))
    } else {
        None
    };

    let mut connection = timeout(SEND_TIMEOUT, async {
        let mut connection = connect(&settings, credentials.as_ref()).await?;
        if let Some(lease) = lease {
            // An address change, opt-out, renewal, or erasure cancels pending rows.
            // Recheck after the handshake and serialize cancellation with the SMTP envelope.
            let db_error = |_| SendError::Transient("smtp_outbox");
            let mut db = runtime.pg().acquire().await.map_err(|_| SendError::Transient("smtp_outbox"))?;
            let mut tx = db.begin().await.map_err(db_error)?;
            sqlx::query("SET LOCAL idle_in_transaction_session_timeout='15s'")
                .execute(&mut *tx).await.map_err(db_error)?;
            let valid: Option<Uuid> = sqlx::query_scalar(
                "SELECT o.message_id FROM reader_email_outbox o JOIN reader_email_sendable s USING(message_id)
                 WHERE o.message_id=$1 AND o.lease_id=$2 AND o.due_at>statement_timestamp()
                 FOR UPDATE OF o"
            ).bind(message_id).bind(lease).fetch_optional(&mut *tx).await.map_err(db_error)?;
            if valid.is_some() {
                let enabled: bool = sqlx::query_scalar("SELECT enabled FROM smtp_settings WHERE singleton")
                    .fetch_one(&mut *tx).await.map_err(db_error)?;
                if !enabled { return Err(SendError::Disabled); }
                submit(&mut connection, &message).await?;
                sqlx::query("UPDATE reader_email_outbox SET lease_id=NULL,finished_at=clock_timestamp(),code=NULL WHERE message_id=$1")
                    .bind(message_id).execute(&mut *tx).await.map_err(db_error)?;
            }
            tx.commit().await.map_err(db_error)?;
        } else {
            submit(&mut connection,&message).await?;
        }
        Ok(connection)
    }).await.map_err(|_| SendError::Transient("smtp_timeout"))??;
    // A final 2xx reply to DATA completes delivery, even if QUIT fails.
    let _ = timeout(QUIT_TIMEOUT, connection.quit()).await;
    Ok(())
}

async fn connect(
    settings: &Settings,
    credentials: Option<&Credentials>,
) -> Result<AsyncSmtpConnection, SendError> {
    let parameters = TlsParameters::builder(settings.host.clone())
        .build_rustls()
        .map_err(|_| SendError::Permanent("smtp_tls"))?;
    let (implicit, starttls) = match settings.security.as_str() {
        "tls" => (Some(parameters), None),
        "starttls" => (None, Some(parameters)),
        _ => return Err(SendError::Permanent("smtp_configuration")),
    };
    let hello = ClientId::default();
    let port =
        u16::try_from(settings.port).map_err(|_| SendError::Permanent("smtp_configuration"))?;
    let mut connection = AsyncSmtpConnection::connect_tokio1(
        (settings.host.as_str(), port),
        Some(CONNECT_TIMEOUT),
        &hello,
        implicit,
        None,
    )
    .await
    .map_err(|error| transport_error(error, "smtp_protocol"))?;
    if let Some(parameters) = starttls {
        if !connection.can_starttls() {
            return Err(SendError::Permanent("smtp_starttls_required"));
        }
        connection
            .starttls(parameters, &hello)
            .await
            .map_err(|error| transport_error(error, "smtp_tls"))?;
    }
    if let Some(credentials) = credentials {
        let response = connection
            .auth(&[Mechanism::Login, Mechanism::Plain], credentials)
            .await
            .map_err(|error| transport_error(error, "smtp_auth"))?;
        if !response.has_code(235) {
            return Err(SendError::Permanent("smtp_auth"));
        }
    }
    Ok(connection)
}

async fn submit(connection: &mut AsyncSmtpConnection, message: &Message) -> Result<(), SendError> {
    connection
        .send(message.envelope(), &message.formatted())
        .await
        .map_err(|error| transport_error(error, "smtp_rejected"))?;
    Ok(())
}

fn transport_error(error: SmtpError, rejection: &'static str) -> SendError {
    // SMTP replies and nested library errors may contain arbitrary text from
    // the relay. Keep only the locally defined categories.
    if error.is_timeout() {
        SendError::Transient("smtp_timeout")
    } else if error.is_tls()
        || std::iter::successors(error.source(), |&source| source.source()).any(|source| {
            source
                .downcast_ref::<io::Error>()
                .and_then(io::Error::get_ref)
                .is_some_and(|cause| cause.is::<rustls::Error>())
        })
    {
        // Lettre wraps Rustls handshake errors in the same variant as socket connect errors.
        SendError::Permanent("smtp_tls")
    } else if error.is_transient() {
        SendError::Transient("smtp_relay_temporary")
    } else if error.is_permanent() || error.is_client() {
        SendError::Permanent(rejection)
    } else if error.is_response() {
        SendError::Permanent("smtp_protocol")
    } else {
        SendError::Transient("smtp_connection")
    }
}
