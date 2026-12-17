pub mod config;
mod derived;
pub mod http;
mod local_file;
pub(crate) mod mail_templates;
pub mod metrics;
pub mod pg;

pub fn init_logging() {
    // SQLx errors, headers, URLs and request bodies are intentionally excluded.
    use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};
    let formatter = tracing_subscriber::fmt::layer()
        .json()
        .with_target(false)
        .with_filter(tracing_subscriber::filter::filter_fn(|metadata| {
            metadata.target().starts_with("audiobook_") && *metadata.level() <= tracing::Level::INFO
        }));
    tracing_subscriber::registry().with(formatter).init();
}

pub mod scan;
pub mod service;
pub(crate) mod smtp;
mod thumbnails;
