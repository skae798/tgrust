use anyhow::{Context, Result, ensure};

use crate::api::Response;

pub async fn open(uri: String, demo: bool) -> Result<Response> {
    ensure!(uri.len() <= 8192, "Ссылка слишком длинная");
    let uri = tgrust::links::normalize(&uri).context("Недопустимая ссылка")?;
    if !demo {
        let target = uri.clone();
        tokio::task::spawn_blocking(move || {
            gio::AppInfo::launch_default_for_uri(&target, None::<&gio::AppLaunchContext>)
        })
        .await??;
    }
    Ok(Response::LinkOpened { uri, demo })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn demo_normalizes_only_existing_safe_core_schemes() {
        for uri in [
            "file:///tmp/private",
            "javascript:alert(1)",
            "data:text/html,test",
            "https://user:pass@example.invalid",
        ] {
            assert!(open(uri.into(), true).await.is_err());
        }
        let Response::LinkOpened { uri, demo } =
            open("example.invalid".into(), true).await.unwrap()
        else {
            panic!()
        };
        assert!(demo);
        assert_eq!(uri, "https://example.invalid/");
    }

    #[test]
    fn native_launch_uses_only_the_isolated_synthetic_handler() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let directory = tempfile::Builder::new()
            .prefix("tgrust-links-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = directory.path();
        for name in ["home", "data/applications", "config", "empty", "runtime"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        std::fs::set_permissions(root.join("runtime"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        let handler = root.join("receiver");
        std::fs::write(
            &handler,
            "#!/bin/sh\nprintf '%s' \"$1\" > \"$TGRUST_LINK_TEST_OUTPUT\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&handler, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.join("data/applications/tgrust-synthetic-link.desktop"), format!("[Desktop Entry]\nType=Application\nName=Synthetic URI receiver\nExec={} %u\nMimeType=x-scheme-handler/https;\nNoDisplay=true\n", handler.display())).unwrap();
        std::fs::write(
            root.join("config/mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/https=tgrust-synthetic-link.desktop\n",
        )
        .unwrap();
        let output = root.join("received-uri");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "links::tests::isolated_receiver_child",
                "--ignored",
            ])
            .env("HOME", root.join("home"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_DIRS", root.join("empty"))
            .env("XDG_CONFIG_DIRS", root.join("empty"))
            .env("XDG_RUNTIME_DIR", root.join("runtime"))
            .env("GIO_USE_VFS", "local")
            .env("TGRUST_LINK_TEST_OUTPUT", &output)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DBUS_STARTER_ADDRESS")
            .env_remove("DBUS_STARTER_BUS_TYPE")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "isolated handler child failed");
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("isolated handler child timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        loop {
            if std::fs::read_to_string(&output)
                .is_ok_and(|uri| uri == "https://example.invalid/synthetic")
            {
                break;
            }
            assert!(Instant::now() < deadline, "synthetic URI was not received");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "internal child fixture; native_launch_uses_only_the_isolated_synthetic_handler supplies private XDG directories"]
    fn isolated_receiver_child() {
        if std::env::var_os("TGRUST_LINK_TEST_OUTPUT").is_none() {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(open("https://example.invalid/synthetic".into(), false))
            .unwrap();
    }
}
