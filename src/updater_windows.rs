use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RELEASE_API: &str = "https://api.github.com/repos/skae798/tgrust/releases/latest";
const DOWNLOADS: &str = "https://github.com/skae798/tgrust/releases/download";
const PREFIX: &str = "native-windows-x86_64-";
const PACKAGE: &str = "tgrust-windows-x86_64";
const ASSET: &str = "tgrust-windows-x86_64.zip";
const TARGET: &str = "x86_64-pc-windows-gnu";
const MAX_METADATA: u64 = 2 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const MAX_EXPANDED: u64 = 1024 * 1024 * 1024;

#[derive(Clone)]
pub struct Installation {
    root: PathBuf,
}

pub enum Outcome {
    Current,
    Installed(u64),
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

struct Update {
    tag: String,
    revision: String,
    build: u64,
    size: u64,
    digest: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    target: String,
    profile: String,
    revision: Option<String>,
    source_dirty: Option<bool>,
    update_build: Option<u64>,
}

pub fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match (
        option_env!("TGRUST_WINDOWS_UPDATE_BUILD"),
        option_env!("TGRUST_SOURCE_REVISION"),
    ) {
        (Some(build), Some(revision)) => {
            format!("{version} · Windows · сборка {build} ({revision})")
        }
        (_, Some(revision)) => format!("{version} · Windows ({revision})"),
        _ => format!("{version} · Windows"),
    }
}

impl Installation {
    pub fn detect(demo: bool) -> Result<Self, &'static str> {
        if demo {
            return Err("Обновления отключены в деморежиме.");
        }
        let unsupported =
            "Установите Windows-выпуск через install-windows.ps1 для автоматических обновлений.";
        let root = gtk::glib::user_data_dir().join("Programs").join("tgrust");
        let installation = Self { root };
        let active = installation.active_dir().map_err(|_| unsupported)?;
        let running = std::env::current_exe().map_err(|_| unsupported)?;
        if running.canonicalize().ok() != active.join("bin/tgrust.exe").canonicalize().ok()
            || !running.is_file()
            || !installation.root.join("tgrust.cmd").is_file()
        {
            return Err(unsupported);
        }
        Ok(installation)
    }

    fn active_dir(&self) -> Result<PathBuf> {
        let name = read_small(File::open(self.root.join("current.txt"))?, 128)?;
        let name = std::str::from_utf8(&name)?.trim();
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
            "Некорректный указатель установки tgrust"
        );
        Ok(self.root.join("versions").join(name))
    }

    pub fn check(&self, progress: impl Fn(u8)) -> Result<Outcome> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_connect(Some(Duration::from_secs(12)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(900)))
            .user_agent("tgrust-windows-updater")
            .build()
            .into();
        let mut response = agent
            .get(RELEASE_API)
            .header("Accept", "application/vnd.github+json")
            .call()
            .context("Не удалось получить сведения о выпуске с GitHub")?;
        let metadata = read_small(response.body_mut().as_reader(), MAX_METADATA)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("update.lock"))?;
        lock.try_lock().context("Обновление уже выполняется")?;
        let installed = read_manifest(&self.active_dir()?)?
            .update_build
            .unwrap_or(0);
        let Some(update) = select_update(serde_json::from_slice(&metadata)?, installed)? else {
            return Ok(Outcome::Current);
        };

        progress(0);
        let mut response = agent
            .get(&format!("{DOWNLOADS}/{}/{ASSET}", update.tag))
            .call()
            .context("Не удалось загрузить Windows-выпуск с GitHub")?;
        let mut archive = tempfile::tempfile()?;
        download(
            response.body_mut().as_reader(),
            &mut archive,
            &update,
            &progress,
        )?;
        archive.rewind()?;
        self.install(archive, &update)?;
        // Use the stable launcher to select the verified version and its own
        // DLL and plugin paths. Older launchers forward the flag asynchronously.
        // Preparation is optional: startup retries it off the GTK thread.
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new(self.root.join("tgrust.exe"))
            .arg("--prepare-media")
            .creation_flags(0x08000000)
            .status();
        progress(100);
        Ok(Outcome::Installed(update.build))
    }

    fn install(&self, archive: impl Read + Seek, update: &Update) -> Result<()> {
        let versions = self.root.join("versions");
        let staging = tempfile::Builder::new()
            .prefix("update-")
            .tempdir_in(&versions)?;
        unpack(archive, staging.path())?;
        let manifest = read_manifest(staging.path())?;
        ensure!(
            manifest.target == TARGET
                && manifest.profile == "release"
                && manifest.source_dirty == Some(false)
                && manifest.update_build == Some(update.build)
                && manifest
                    .revision
                    .as_deref()
                    .is_some_and(|rev| rev.len() == 40
                        && rev.bytes().all(|byte| byte.is_ascii_hexdigit())
                        && rev.starts_with(&update.revision))
                && staging.path().join("bin/tgrust.exe").is_file()
                && staging.path().join("tgrust.cmd").is_file(),
            "Пакет не соответствует выпуску Windows"
        );
        let name = staging
            .path()
            .file_name()
            .context("Недопустимый путь установки")?;
        let mut pointer = tempfile::NamedTempFile::new_in(&self.root)?;
        writeln!(
            pointer,
            "{}",
            name.to_str().context("Недопустимое имя установки")?
        )?;
        pointer.as_file().sync_all()?;
        pointer
            .persist(self.root.join("current.txt"))
            .context("Не удалось переключить установленную версию")?;
        let _ = staging.keep();
        Ok(())
    }
}

fn read_small(read: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    read.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "Сведения о выпуске слишком большие"
    );
    Ok(bytes)
}

fn read_manifest(path: &Path) -> Result<Manifest> {
    Ok(serde_json::from_slice(&read_small(
        File::open(path.join("build-manifest.json"))?,
        MAX_METADATA,
    )?)?)
}

fn select_update(release: Release, installed: u64) -> Result<Option<Update>> {
    let Some(version) = release.tag_name.strip_prefix(PREFIX) else {
        return Ok(None);
    };
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let (number, revision) = version
        .split_once('-')
        .context("Недопустимый тег Windows")?;
    let build: u64 = number
        .parse()
        .context("Недопустимый номер сборки Windows")?;
    ensure!(
        revision.len() == 12 && revision.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Недопустимая ревизия Windows"
    );
    ensure!(
        build > 0 && build.to_string() == number,
        "Недопустимый номер сборки Windows"
    );
    if build <= installed {
        return Ok(None);
    }
    let mut assets = release.assets.iter().filter(|asset| asset.name == ASSET);
    let asset = assets.next().context("В выпуске отсутствует Windows ZIP")?;
    ensure!(
        assets.next().is_none()
            && asset.state == "uploaded"
            && (1..=MAX_ARCHIVE).contains(&asset.size),
        "Недопустимый Windows ZIP"
    );
    let digest = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .context("GitHub не предоставил SHA-256 для Windows ZIP")?;
    Ok(Some(Update {
        tag: release.tag_name.clone(),
        revision: revision.to_owned(),
        build,
        size: asset.size,
        digest: digest.to_owned(),
    }))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn download(
    mut read: impl Read,
    mut file: impl Write,
    update: &Update,
    progress: impl Fn(u8),
) -> Result<()> {
    let mut sha = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    let mut last = 0;
    loop {
        let count = read.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        ensure!(bytes <= update.size, "Размер ZIP превышает размер выпуска");
        sha.update(&buffer[..count]);
        file.write_all(&buffer[..count])?;
        let percent = (99 * bytes / update.size) as u8;
        if percent != last {
            progress(percent);
            last = percent;
        }
    }
    ensure!(
        bytes == update.size && hex(&sha.finalize()).eq_ignore_ascii_case(&update.digest),
        "SHA-256 или размер ZIP не совпадает"
    );
    Ok(())
}

fn unpack(archive: impl Read + Seek, destination: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(archive)?;
    ensure!(zip.len() <= 24_000, "Слишком много файлов в Windows ZIP");
    let mut remaining = MAX_EXPANDED;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let path = entry.enclosed_name().context("Недопустимый путь в ZIP")?;
        let relative = path
            .strip_prefix(PACKAGE)
            .context("Недопустимый каталог в ZIP")?;
        ensure!(
            !entry.is_symlink()
                && relative.components().all(|part| {
                    let std::path::Component::Normal(name) = part else {
                        return false;
                    };
                    let name = name.to_string_lossy();
                    !name.is_empty()
                        && !name.contains([':', '<', '>', '"', '|', '?', '*', '\\'])
                        && !name.ends_with(['.', ' '])
                        && !name.chars().any(char::is_control)
                }),
            "Недопустимый файл в ZIP"
        );
        let path = destination.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(path)?;
            continue;
        }
        ensure!(
            entry.is_file() && entry.size() <= remaining,
            "Недопустимый размер распакованного ZIP"
        );
        fs::create_dir_all(path.parent().context("Не найден каталог ZIP")?)?;
        let mut file = File::options().write(true).create_new(true).open(path)?;
        let size = entry.size();
        let written = io::copy(&mut (&mut entry).take(size + 1), &mut file)?;
        ensure!(written == size, "Некорректный размер файла в ZIP");
        remaining -= written;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;

    const REVISION: &str = "123456789abc123456789abc123456789abc1234";

    fn release(data: &[u8]) -> Release {
        Release {
            tag_name: format!("{PREFIX}42-{}", &REVISION[..12]),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: ASSET.into(),
                state: "uploaded".into(),
                size: data.len() as u64,
                digest: Some(format!("sha256:{}", hex(&Sha256::digest(data)))),
            }],
        }
    }

    fn package(build: u64, extra: Option<&str>) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let manifest = serde_json::json!({
            "profile": "release",
            "target": TARGET,
            "revision": REVISION,
            "sourceDirty": false,
            "updateBuild": build,
        });
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in [
            ("build-manifest.json", manifest.to_string()),
            ("bin/tgrust.exe", "fixture".into()),
            ("tgrust.cmd", "fixture".into()),
        ] {
            zip.start_file(format!("{PACKAGE}/{name}"), options)
                .unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        if let Some(name) = extra {
            zip.start_file(name, options).unwrap();
            zip.write_all(b"fixture").unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn selects_only_new_windows_builds_and_verifies_download() {
        let data = b"test";
        assert!(select_update(release(data), 42).unwrap().is_none());
        let mut wrong = release(data);
        wrong.tag_name = "native-fedora45-43-123456789abc".into();
        assert!(select_update(wrong, 41).unwrap().is_none());
        let mut draft = release(data);
        draft.draft = true;
        assert!(select_update(draft, 41).unwrap().is_none());
        let mut unsigned = release(data);
        unsigned.assets[0].digest = None;
        assert!(select_update(unsigned, 41).is_err());
        let update = select_update(release(data), 41).unwrap().unwrap();
        assert!(download(&b"FAIL"[..], io::sink(), &update, |_| {}).is_err());
        assert!(download(&data[..3], io::sink(), &update, |_| {}).is_err());
        let mut result = Vec::new();
        download(&data[..], &mut result, &update, |_| {}).unwrap();
        assert_eq!(&result, data);
    }

    #[test]
    fn activates_only_a_complete_archive_and_preserves_previous_version() {
        let temp = tempfile::tempdir().unwrap();
        let installation = Installation {
            root: temp.path().into(),
        };
        let old = temp.path().join("versions/old");
        fs::create_dir_all(&old).unwrap();
        fs::write(temp.path().join("current.txt"), "old\n").unwrap();
        fs::write(old.join("sentinel"), b"previous build").unwrap();

        for data in [package(41, None), package(42, Some("outside.txt"))] {
            let update = select_update(release(&data), 41).unwrap().unwrap();
            assert!(installation.install(Cursor::new(data), &update).is_err());
            assert_eq!(installation.active_dir().unwrap(), old);
            assert_eq!(
                fs::read_dir(temp.path().join("versions")).unwrap().count(),
                1
            );
        }
        let data = package(42, None);
        let update = select_update(release(&data), 41).unwrap().unwrap();
        installation.install(Cursor::new(data), &update).unwrap();
        let active = installation.active_dir().unwrap();
        assert_eq!(read_manifest(&active).unwrap().update_build, Some(42));
        assert!(active.join("bin/tgrust.exe").exists());
        assert!(old.join("sentinel").exists());
    }
}
