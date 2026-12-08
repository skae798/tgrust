use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::ensure;
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use grammers_client::tl::enums;
use grammers_session::updates::UpdatesLike;
#[cfg(feature = "legacy-gtk")]
use gtk::gdk;
use tokio::sync::{mpsc, watch};

/// A bounded module grid, shared by native GTK and the webview. Never log it:
/// the modules carry the same authorization capability as the Telegram token.
pub struct Matrix {
    pub size: u32,
    pub rows: Vec<String>,
}

pub fn matrix(token: &[u8]) -> Result<Matrix> {
    ensure!(
        !token.is_empty() && token.len() <= 4096,
        "Некорректный код входа"
    );
    let url = format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(token));
    matrix_text(&url)
}

/// Encode a bounded plain payload. GTK and Preview share the same grid renderer.
pub fn matrix_text(value: &str) -> Result<Matrix> {
    ensure!(value.len() <= 8192, "Слишком длинное содержимое QR-кода");
    use qrcodegen::{QrCode, QrCodeEcc};
    let code = QrCode::encode_text(value, QrCodeEcc::Medium)
        .map_err(|_| anyhow::anyhow!("Не удалось создать QR-код"))?;
    const BORDER: i32 = 4;
    let size = code.size() + BORDER * 2;
    let rows = (0..size)
        .map(|y| {
            (0..size)
                .map(|x| {
                    if code.get_module(x - BORDER, y - BORDER) {
                        '1'
                    } else {
                        '0'
                    }
                })
                .collect()
        })
        .collect();
    Ok(Matrix {
        size: size as u32,
        rows,
    })
}

#[cfg(feature = "legacy-gtk")]
pub fn texture(token: &[u8]) -> Result<gdk::MemoryTexture> {
    let grid = matrix(token)?;
    let cells = grid.size as usize;
    let scale = (220 / cells).max(1);
    let width = cells * scale;
    let row_length = width * 3;
    let mut pixels = Vec::with_capacity(width * row_length);
    for y in 0..width {
        for x in 0..width {
            let value = if grid.rows[y / scale].as_bytes()[x / scale] == b'1' {
                0
            } else {
                255
            };
            pixels.extend_from_slice(&[value, value, value]);
        }
    }
    Ok(gdk::MemoryTexture::new(
        width as i32,
        width as i32,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(pixels),
        row_length,
    ))
}

fn remaining(expires: i32, now: SystemTime) -> Duration {
    // Keep the presented token until its server expiry, including small clock skew.
    let expiry = UNIX_EPOCH + Duration::from_secs(expires.max(0) as u64);
    expiry
        .duration_since(now)
        .unwrap_or(Duration::ZERO)
        .clamp(Duration::from_secs(1), Duration::from_secs(60))
}

fn accepted(update: &UpdatesLike) -> bool {
    let is_login = |update: &enums::Update| matches!(update, enums::Update::LoginToken);
    match update {
        UpdatesLike::Updates(enums::Updates::UpdateShort(update)) => is_login(&update.update),
        UpdatesLike::Updates(enums::Updates::Updates(update)) => {
            update.updates.iter().any(is_login)
        }
        UpdatesLike::Updates(enums::Updates::Combined(update)) => {
            update.updates.iter().any(is_login)
        }
        UpdatesLike::ConnectionClosed => true,
        _ => false,
    }
}

pub async fn wait(
    updates: &mut mpsc::Receiver<UpdatesLike>,
    cancel: &mut watch::Receiver<bool>,
    expires: i32,
) -> Result<bool> {
    let deadline = tokio::time::Instant::now() + remaining(expires, SystemTime::now());
    loop {
        tokio::select! {
            biased;
            _ = cancel.changed() => return Ok(false),
            _ = tokio::time::sleep_until(deadline) => return Ok(true),
            update = updates.recv() => {
                if accepted(&update.context("Соединение с Telegram завершилось")?) {
                    return Ok(true);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_client::tl::types;

    #[test]
    fn module_grids_keep_quiet_zones_and_reject_empty_or_oversize_credentials() {
        let grid = matrix(b"fictional-test-token").unwrap();
        let size = grid.size as usize;
        assert!((29..=185).contains(&size));
        assert_eq!(grid.rows.len(), size);
        assert!(
            grid.rows
                .iter()
                .all(|r| r.len() == size && r.bytes().all(|b| matches!(b, b'0' | b'1')))
        );
        for (y, row) in grid.rows.iter().enumerate() {
            for (x, cell) in row.bytes().enumerate() {
                if x < 4 || y < 4 || x >= size - 4 || y >= size - 4 {
                    assert_eq!(cell, b'0');
                }
            }
        }
        assert!(grid.rows[4..11].iter().all(|row| row.as_bytes()[4] == b'1'));
        assert!(matrix(&[]).is_err());
        assert!(matrix(&[0; 4097]).is_err());
        let demo = matrix_text("tgrust Preview: fictional QR demonstration").unwrap();
        assert_ne!(demo.rows, grid.rows);
    }

    #[test]
    fn qr_expiration_obeys_server_timestamp_with_retry_bounds() {
        let now = UNIX_EPOCH + Duration::from_secs(100);
        assert_eq!(remaining(125, now), Duration::from_secs(25));
        assert_eq!(remaining(90, now), Duration::from_secs(1));
        assert_eq!(remaining(800, now), Duration::from_secs(60));
    }

    #[tokio::test]
    async fn qr_wait_wakes_for_telegram_confirmation_and_cancels() {
        let (tx, mut updates) = mpsc::channel(2);
        let (cancel, mut receiver) = watch::channel(false);
        let accepted = types::UpdateShort {
            update: enums::Update::LoginToken,
            date: 0,
        };
        tx.send(UpdatesLike::Updates(accepted.into()))
            .await
            .unwrap();
        let deadline = i32::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 30,
        )
        .unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                wait(&mut updates, &mut receiver, deadline)
            )
            .await
            .unwrap()
            .unwrap()
        );

        cancel.send_replace(true);
        tx.send(UpdatesLike::ConnectionClosed).await.unwrap();
        assert!(!wait(&mut updates, &mut receiver, deadline).await.unwrap());
    }

    #[cfg(feature = "legacy-gtk")]
    #[test]
    #[ignore = "requires a graphical display"]
    fn login_qr_builds_a_scan_sized_texture() {
        gtk::test_synced(|| {
            use gtk::prelude::*;
            let paint = texture(&[0, 1, 32, 250, 255]).unwrap();
            assert_eq!(paint.width(), paint.height());
            assert!((100..=220).contains(&paint.width()));
            assert!(texture(&[]).is_err());
        });
    }
}
