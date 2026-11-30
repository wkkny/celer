//! Link test: pair Celer with a phone as a WhatsApp linked device and print
//! incoming messages to the terminal. No UI; this only proves the connection.
//!
//!   cargo run --bin wa_link
//!
//! Scan the QR code from WhatsApp > Settings > Linked devices > Link a device.
//! The session is stored in `~/Library/Application Support/celer/whatsapp.db`,
//! so later runs reconnect without scanning. Delete that file to unlink locally.
//!
//! Pass `--qr-file <path.svg>` to also write each QR code as an SVG, for when
//! the terminal can't display it.

use std::path::PathBuf;

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;
use whatsapp_rust::prelude::*;

fn session_path() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let dir = home.join("Library/Application Support/celer");
    std::fs::create_dir_all(&dir).expect("create session directory");
    dir.join("whatsapp.db")
}

fn qr_file() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    let ix = args.iter().position(|a| a == "--qr-file")?;
    args.get(ix + 1).map(PathBuf::from)
}

fn print_qr(code: &str) {
    match QrCode::new(code.as_bytes()) {
        Ok(qr) => {
            if let Some(path) = qr_file() {
                let svg = qr
                    .render::<qrcode::render::svg::Color>()
                    .min_dimensions(320, 320)
                    .quiet_zone(true)
                    .build();
                if let Err(e) = std::fs::write(&path, svg) {
                    println!("Could not write {}: {e}", path.display());
                } else {
                    println!("QR written to {}", path.display());
                }
            }
            let image = qr
                .render::<Dense1x2>()
                .dark_color(Dense1x2::Light)
                .light_color(Dense1x2::Dark)
                .quiet_zone(true)
                .build();
            println!("{image}");
        }
        Err(e) => println!("Could not render QR ({e}); raw code:\n{code}"),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = session_path();
    println!("Session store: {}", db.display());

    let store = SqliteStore::new(db.to_string_lossy().as_ref()).await?;
    let bot = Bot::builder()
        .with_backend(store)
        .on_qr_code(|code, timeout| async move {
            println!(
                "\nScan with WhatsApp > Settings > Linked devices > Link a device \
                 (valid for {}s):",
                timeout.as_secs()
            );
            print_qr(&code);
        })
        .on_connected(|_client| async {
            if let Some(path) = qr_file() {
                let _ = std::fs::remove_file(path);
            }
            println!("✅ Connected. Waiting for messages (Ctrl+C to quit)…");
        })
        .on_logged_out(|_info| async {
            println!("❌ Logged out. Delete the session file and run again to re-link.");
        })
        .on_message(|ctx| async move {
            let src = &ctx.info.source;
            let who = if src.is_from_me {
                "me".to_string()
            } else if ctx.info.push_name.is_empty() {
                src.sender.to_string()
            } else {
                ctx.info.push_name.clone()
            };
            let text = ctx
                .message
                .text_content()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("<{}>", ctx.info.r#type));
            let place = if src.is_group {
                format!(" in {}", src.chat)
            } else {
                String::new()
            };
            println!(
                "[{}] {who}{place}: {text}",
                ctx.info.timestamp.with_timezone(&chrono::Local).format("%H:%M")
            );
        })
        .build()
        .await?;

    let mut handle = bot.spawn();
    tokio::select! {
        _ = &mut handle => {}
        _ = tokio::signal::ctrl_c() => {
            println!("\nShutting down…");
            handle.shutdown().await;
        }
    }
    Ok(())
}
