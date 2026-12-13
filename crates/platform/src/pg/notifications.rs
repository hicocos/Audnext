use std::{
    io,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use anyhow::{Context, ensure};
use serde_json::json;
use sqlx::{Connection, PgConnection};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::watch,
    time::{self, MissedTickBehavior},
};
use uuid::Uuid;

use super::Error;
use crate::http::Runtime;

const CAPACITY: i64 = 256;
const LOCK: i64 = 6_064_872_027;
const RESPONSE_HEAD_BYTES: usize = 8192;
const RESPONSE_HEADERS: usize = 32;

pub(crate) struct Relay {
    addr: SocketAddr,
    path: String,
}

impl Relay {
    pub(crate) fn from_env() -> anyhow::Result<Option<Self>> {
        let endpoint = match std::env::var("AB_NOTIFICATION_RELAY") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let url = url::Url::parse(&endpoint)
            .map_err(|_| anyhow::anyhow!("invalid AB_NOTIFICATION_RELAY"))?;
        let ip: IpAddr = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.into(),
            Some(url::Host::Ipv6(ip)) => ip.into(),
            _ => anyhow::bail!("AB_NOTIFICATION_RELAY requires a numeric loopback address"),
        };
        ensure!(
            ip.is_loopback()
                && url.scheme() == "http"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path().len() <= 256,
            "invalid AB_NOTIFICATION_RELAY"
        );
        Ok(Some(Self {
            addr: SocketAddr::new(
                ip,
                url.port_or_known_default().context("missing relay port")?,
            ),
            path: url.path().to_owned(),
        }))
    }

    async fn deliver(&self, id: Uuid, status: &str) -> &'static str {
        let body =
            json!({"event":"feedback_updated","notification_id":id,"status":status}).to_string();
        let response = time::timeout(Duration::from_secs(2), async {
            let mut socket = TcpStream::connect(self.addr).await?;
            let request = format!(
                "POST {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Type: application/json\r\nIdempotency-Key: {id}\r\nContent-Length: {}\r\n\r\n{body}",
                self.path, self.addr, body.len()
            );
            socket.write_all(request.as_bytes()).await?;
            let mut head = [0; RESPONSE_HEAD_BYTES];
            let mut size = 0;
            while size < head.len() {
                let read = socket.read(&mut head[size..]).await?;
                if read == 0 {
                    break;
                }
                size += read;
                let mut headers = [httparse::EMPTY_HEADER; RESPONSE_HEADERS];
                let mut response = httparse::Response::new(&mut headers);
                match response.parse(&head[..size]) {
                    Ok(httparse::Status::Complete(_)) => return Ok(response.code),
                    Ok(httparse::Status::Partial) => {}
                    Err(_) => break,
                }
            }
            Ok::<_, io::Error>(None)
        }).await;
        match response {
            Ok(Ok(Some(200..=299))) => "delivered",
            Ok(Ok(Some(300..=399))) => "redirect",
            Ok(Ok(Some(_))) => "http_error",
            Ok(Ok(None)) => "invalid_response",
            Ok(Err(_)) => "connection",
            Err(_) => "timeout",
        }
    }
}

async fn lock(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK)
        .execute(conn)
        .await?;
    Ok(())
}

async fn active(conn: &mut PgConnection) -> Result<i64, Error> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM notification_deliveries WHERE state IN ('queued','sending')",
    )
    .fetch_one(conn)
    .await?)
}

pub(crate) async fn enqueue(conn: &mut PgConnection, id: Uuid) -> Result<(), Error> {
    lock(conn).await?;
    let state = if active(conn).await? < CAPACITY {
        "queued"
    } else {
        "capacity"
    };
    sqlx::query("INSERT INTO notification_deliveries(notification_id,state) VALUES($1,$2)")
        .bind(id)
        .bind(state)
        .execute(conn)
        .await?;
    Ok(())
}

pub(crate) async fn retry(conn: &mut PgConnection, id: Uuid) -> Result<(), Error> {
    lock(conn).await?;
    if active(conn).await? >= CAPACITY {
        return Err(Error::Quota("notification_queue", CAPACITY, 2));
    }
    let affected = sqlx::query(
        "UPDATE notification_deliveries SET state='queued',attempts=0,due_at=clock_timestamp(),error_code=NULL
         WHERE notification_id=$1 AND state IN ('failed','capacity')",
    ).bind(id).execute(conn).await?.rows_affected();
    if affected == 0 {
        return Err(Error::Missing);
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Delivery {
    notification_id: Uuid,
    status: String,
    attempts: i32,
}

async fn tick(runtime: &Runtime, relay: &Relay) -> Result<(), Error> {
    let lease = Uuid::new_v4();
    let mut conn = runtime.pg().acquire().await?;
    let mut tx = conn.begin().await?;
    lock(&mut tx).await?;
    sqlx::query(
        "WITH expired AS (
            UPDATE notification_deliveries
            SET state=CASE WHEN attempts=4 THEN 'failed' ELSE 'queued' END,
                lease_id=NULL,lease_until=NULL,error_code='lease_expired'
            WHERE state='sending' AND lease_until<=clock_timestamp()
            RETURNING notification_id
         )
         UPDATE notification_attempts a SET ended_at=clock_timestamp(),result='lease_expired'
         FROM expired e WHERE a.notification_id=e.notification_id AND a.ended_at IS NULL",
    )
    .execute(&mut *tx)
    .await?;
    let delivery: Option<Delivery> = sqlx::query_as(
        "WITH candidate AS (
            SELECT notification_id FROM notification_deliveries WHERE state='queued' AND due_at<=clock_timestamp()
              AND NOT EXISTS (SELECT FROM notification_deliveries WHERE state='sending')
            ORDER BY due_at,notification_id LIMIT 1 FOR UPDATE SKIP LOCKED
         ), sending AS (
            UPDATE notification_deliveries d SET state='sending',lease_id=$1,lease_until=clock_timestamp()+interval '10 seconds',attempts=attempts+1
            FROM candidate c WHERE d.notification_id=c.notification_id RETURNING d.notification_id,d.attempts
         ), logged AS (
            INSERT INTO notification_attempts(notification_id,lease_id,attempt)
            SELECT notification_id,$1,attempts FROM sending
         )
         SELECT s.notification_id,s.attempts,n.status FROM sending s JOIN feedback_notifications n USING(notification_id)",
    ).bind(lease).fetch_optional(&mut *tx).await?;
    tx.commit().await?;
    drop(conn);
    let Some(delivery) = delivery else {
        return Ok(());
    };
    let result = relay
        .deliver(delivery.notification_id, &delivery.status)
        .await;
    let state = match (result, delivery.attempts) {
        ("delivered", _) => "delivered",
        ("redirect", _) | (_, 4) => "failed",
        _ => "queued",
    };
    let mut conn = runtime.pg().acquire().await?;
    sqlx::query(
        "WITH finished AS (
            UPDATE notification_deliveries
            SET state=$3,lease_id=NULL,lease_until=NULL,error_code=nullif($4,'delivered'),
                due_at=clock_timestamp()+$5*interval '1 second'
            WHERE notification_id=$1 AND lease_id=$2 AND lease_until>clock_timestamp() RETURNING notification_id
         )
         UPDATE notification_attempts a SET ended_at=clock_timestamp(),result=$4
         FROM finished f WHERE a.notification_id=f.notification_id AND a.lease_id=$2",
    ).bind(delivery.notification_id).bind(lease).bind(state).bind(result).bind(1_i32 << delivery.attempts)
     .execute(&mut *conn).await?;
    Ok(())
}

pub(crate) async fn run(runtime: Runtime, mut stop: watch::Receiver<bool>) -> anyhow::Result<()> {
    let Some(relay) = runtime.notification_relay() else {
        return Ok(());
    };
    let mut ticks = time::interval(Duration::from_secs(1));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = stop.changed() => return Ok(()),
            _ = ticks.tick() => {}
        }
        if !runtime.worker_database_ready() {
            continue;
        }
        if let Err(error) = tick(&runtime, relay).await {
            tracing::debug!(event = "notification_tick_failed", cause = error.category());
        }
    }
}
