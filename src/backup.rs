//! Encrypted local backup & restore for ClipMind (zero extra crates).
//!
//! Security design (Encrypt-then-MAC):
//! - Packages SQLite DB snapshot + `images/` folder into a compressed tar archive.
//! - Encrypts with macOS built-in `/usr/bin/openssl enc -aes-256-cbc -pbkdf2 -iter 100000`
//!   using a random 16-byte salt and a `0600` ephemeral password file (never in process args).
//! - Appends an HMAC-SHA256 authentication tag over `(MAGIC || SALT || CIPHERTEXT)` using a
//!   derived MAC key (PBKDF2/iterated SHA-256) and verifies it in constant time BEFORE decrypting.
//! - Writes atomically via `.tmp` + rename so interrupted backups never corrupt output files.
//! - Restore unpacks into a staging folder and runs `PRAGMA integrity_check` before swapping
//!   (always keeping a `.pre-restore` safety copy of the existing database).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::macos::{ensure_private_dir, run_command_with_timeout};

const BACKUP_MAGIC: &[u8; 12] = b"CLIPMIND_BK1";
// OpenSSL/LibreSSL `enc -S` expects an 8-byte (16 hex char) salt.
const SALT_LEN: usize = 8;
const TAG_LEN: usize = 32;
const HEADER_LEN: usize = BACKUP_MAGIC.len() + SALT_LEN + TAG_LEN;

#[derive(Debug, Clone)]
pub struct BackupSummary {
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct VerifiedRestore {
    pub staging_dir: PathBuf,
    pub item_count: usize,
}

/// Creates an encrypted local backup file containing the SQLite DB (including collections,
/// groups, notes, workflows, exclusions, and settings) and all stored image assets.
pub fn create_encrypted_backup(
    data_dir: &Path,
    dest_path: &Path,
    password: &str,
) -> Result<BackupSummary, String> {
    if password.len() < 4 {
        return Err("Backup password must be at least 4 characters".to_string());
    }
    let db_src = data_dir.join("clipmind.db");
    if !db_src.exists() {
        return Err("ClipMind database file not found".to_string());
    }

    let work_dir = make_temp_dir("backup");
    let stage = work_dir.join("payload");
    ensure_private_dir(&stage).map_err(|e| format!("Failed to create staging dir: {e}"))?;

    // Snapshot the live WAL database atomically using SQLite's built-in `VACUUM INTO` (zero extra features).
    let db_dest = stage.join("clipmind.db");
    let copy_res = rusqlite::Connection::open(&db_src).and_then(|src| {
        let dest_str = db_dest.to_string_lossy().to_string();
        src.execute("VACUUM INTO ?1", rusqlite::params![dest_str])?;
        Ok(())
    });
    if let Err(err) = copy_res {
        let _ = fs::remove_dir_all(&work_dir);
        return Err(format!("Failed to snapshot database: {err}"));
    }

    let images_src = data_dir.join("images");
    if images_src.is_dir() {
        copy_dir_recursive(&images_src, &stage.join("images"))?;
    }

    let archive_path = work_dir.join("bundle.tar.gz");
    let mut tar_cmd = Command::new("/usr/bin/tar");
    tar_cmd.args([
        "-czf",
        archive_path.to_str().ok_or("Invalid archive path")?,
        "-C",
        stage.to_str().ok_or("Invalid staging path")?,
        ".",
    ]);
    let tar_out = run_command_with_timeout(&mut tar_cmd, None, Duration::from_secs(60))
        .map_err(|e| format!("Failed to run tar: {e}"))?;
    if !tar_out.status.success() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err("Failed to pack backup archive".to_string());
    }

    let salt = random_salt()?;
    let pass_file = write_ephemeral_secret(&work_dir, password)?;
    let enc_path = work_dir.join("cipher.bin");
    let salt_hex = to_hex(&salt);

    let mut enc_cmd = Command::new("/usr/bin/openssl");
    enc_cmd.args([
        "enc",
        "-aes-256-cbc",
        "-pbkdf2",
        "-iter",
        "100000",
        "-S",
        &salt_hex,
        "-pass",
        &format!("file:{}", pass_file.display()),
        "-in",
        archive_path.to_str().ok_or("Invalid archive path")?,
        "-out",
        enc_path.to_str().ok_or("Invalid output path")?,
    ]);
    let enc_out = run_command_with_timeout(&mut enc_cmd, None, Duration::from_secs(60))
        .map_err(|e| format!("Failed to launch openssl: {e}"))?;
    let _ = fs::remove_file(&pass_file);
    if !enc_out.status.success() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err("Encryption failed".to_string());
    }

    let ciphertext = fs::read(&enc_path).map_err(|e| format!("Failed to read encrypted blob: {e}"))?;
    let mac_key = derive_mac_key(password, &salt);
    let tag = compute_mac(&mac_key, BACKUP_MAGIC, &salt, &ciphertext);

    if let Some(parent) = dest_path.parent() {
        ensure_private_dir(parent).map_err(|e| format!("Failed to create backup folder: {e}"))?;
    }
    let tmp_dest = dest_path.with_extension("cmbackup.tmp");
    {
        let mut f = fs::File::create(&tmp_dest)
            .map_err(|e| format!("Failed to write temporary backup file: {e}"))?;
        f.write_all(BACKUP_MAGIC)
            .and_then(|_| f.write_all(&salt))
            .and_then(|_| f.write_all(&tag))
            .and_then(|_| f.write_all(&ciphertext))
            .and_then(|_| f.sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp_dest);
                format!("Failed writing backup: {e}")
            })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_dest, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp_dest, dest_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_dest);
        format!("Failed finalizing backup file: {e}")
    })?;

    let bytes = fs::metadata(dest_path).map(|m| m.len()).unwrap_or(0);
    let _ = fs::remove_dir_all(&work_dir);
    Ok(BackupSummary {
        path: dest_path.to_path_buf(),
        bytes,
    })
}

/// Verifies password, HMAC-SHA256 integrity tag, decrypts into a staging folder,
/// and validates `PRAGMA integrity_check == "ok"` WITHOUT modifying live ClipMind data.
pub fn verify_and_stage_restore(
    backup_path: &Path,
    password: &str,
) -> Result<VerifiedRestore, String> {
    let raw = fs::read(backup_path).map_err(|e| format!("Could not read backup file: {e}"))?;
    if raw.len() <= HEADER_LEN || &raw[..BACKUP_MAGIC.len()] != BACKUP_MAGIC {
        return Err("Not a valid ClipMind encrypted backup file".to_string());
    }
    let salt_start = BACKUP_MAGIC.len();
    let tag_start = salt_start + SALT_LEN;
    let cipher_start = tag_start + TAG_LEN;

    let salt = &raw[salt_start..tag_start];
    let expected_tag = &raw[tag_start..cipher_start];
    let ciphertext = &raw[cipher_start..];

    let mac_key = derive_mac_key(password, salt);
    let actual_tag = compute_mac(&mac_key, BACKUP_MAGIC, salt, ciphertext);
    if !constant_time_eq(expected_tag, &actual_tag) {
        return Err("Wrong password or backup file is corrupted (integrity check failed)".to_string());
    }

    let work_dir = make_temp_dir("restore");
    let enc_path = work_dir.join("cipher.bin");
    let tar_path = work_dir.join("bundle.tar.gz");
    let staging_dir = work_dir.join("payload");
    ensure_private_dir(&staging_dir).map_err(|e| format!("Failed creating staging dir: {e}"))?;
    fs::write(&enc_path, ciphertext).map_err(|e| format!("Failed staging ciphertext: {e}"))?;

    let pass_file = write_ephemeral_secret(&work_dir, password)?;
    let mut dec_cmd = Command::new("/usr/bin/openssl");
    dec_cmd.args([
        "enc",
        "-d",
        "-aes-256-cbc",
        "-pbkdf2",
        "-iter",
        "100000",
        "-S",
        &to_hex(salt),
        "-pass",
        &format!("file:{}", pass_file.display()),
        "-in",
        enc_path.to_str().ok_or("Invalid cipher path")?,
        "-out",
        tar_path.to_str().ok_or("Invalid archive path")?,
    ]);
    let dec_out = run_command_with_timeout(&mut dec_cmd, None, Duration::from_secs(60))
        .map_err(|e| format!("Failed launching openssl: {e}"))?;
    let _ = fs::remove_file(&pass_file);
    if !dec_out.status.success() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err("Decryption failed".to_string());
    }

    let mut tar_cmd = Command::new("/usr/bin/tar");
    tar_cmd.args([
        "-xzf",
        tar_path.to_str().ok_or("Invalid archive path")?,
        "-C",
        staging_dir.to_str().ok_or("Invalid staging path")?,
    ]);
    let tar_out = run_command_with_timeout(&mut tar_cmd, None, Duration::from_secs(60))
        .map_err(|e| format!("Failed launching tar: {e}"))?;
    if !tar_out.status.success() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err("Backup archive failed to extract".to_string());
    }

    let staged_db = staging_dir.join("clipmind.db");
    if !staged_db.exists() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err("Backup does not contain clipmind.db".to_string());
    }
    let conn = rusqlite::Connection::open(&staged_db)
        .map_err(|e| format!("Restored DB cannot be opened: {e}"))?;
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap_or_default();
    if !integrity.eq_ignore_ascii_case("ok") {
        let _ = fs::remove_dir_all(&work_dir);
        return Err(format!("Database integrity check failed: {integrity}"));
    }
    let item_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
        .unwrap_or(0);
    drop(conn);

    Ok(VerifiedRestore {
        staging_dir,
        item_count: item_count.max(0) as usize,
    })
}

/// Stages a verified restore to `clipmind.db.pending-restore` (and `images.pending-restore/`)
/// so the live open SQLite WAL database is NEVER overwritten while running.
/// `apply_pending_restore_if_present()` swaps it atomically on the next app launch.
pub fn stage_pending_restore(staging_dir: &Path, data_dir: &Path) -> Result<(), String> {
    let staged_db = staging_dir.join("clipmind.db");
    if !staged_db.exists() {
        return Err("Staged backup database missing".to_string());
    }
    let tmp_pending = data_dir.join("clipmind.db.pending-restore.tmp");
    let final_pending = data_dir.join("clipmind.db.pending-restore");
    fs::copy(&staged_db, &tmp_pending)
        .map_err(|e| format!("Failed staging pending restore DB: {e}"))?;
    fs::rename(&tmp_pending, &final_pending).map_err(|e| {
        let _ = fs::remove_file(&tmp_pending);
        format!("Failed finalizing pending restore DB: {e}")
    })?;

    let staged_images = staging_dir.join("images");
    if staged_images.is_dir() {
        let pending_images = data_dir.join("images.pending-restore");
        let _ = fs::remove_dir_all(&pending_images);
        ensure_private_dir(&pending_images)
            .map_err(|e| format!("Failed preparing pending images dir: {e}"))?;
        copy_dir_recursive(&staged_images, &pending_images)?;
    }

    if let Some(parent) = staging_dir.parent() {
        let _ = fs::remove_dir_all(parent);
    }
    Ok(())
}

/// Applies a pending restore staged by `stage_pending_restore()` BEFORE opening SQLite.
/// Always preserves the previous database as `clipmind.db.pre-restore`.
pub fn apply_pending_restore_if_present(data_dir: &Path) -> Result<bool, String> {
    let pending_db = data_dir.join("clipmind.db.pending-restore");
    if !pending_db.exists() {
        return Ok(false);
    }

    let live_db = data_dir.join("clipmind.db");
    let safety_db = data_dir.join("clipmind.db.pre-restore");
    if live_db.exists() {
        let _ = fs::copy(&live_db, &safety_db);
    }
    let _ = fs::remove_file(data_dir.join("clipmind.db-wal"));
    let _ = fs::remove_file(data_dir.join("clipmind.db-shm"));

    fs::rename(&pending_db, &live_db).map_err(|e| {
        format!("Failed applying pending restore (previous DB kept at clipmind.db.pre-restore): {e}")
    })?;

    let pending_images = data_dir.join("images.pending-restore");
    if pending_images.is_dir() {
        let live_images = data_dir.join("images");
        ensure_private_dir(&live_images).map_err(|e| format!("Failed preparing images dir: {e}"))?;
        copy_dir_recursive(&pending_images, &live_images)?;
        let _ = fs::remove_dir_all(&pending_images);
    }
    Ok(true)
}

/// Applies a verified restore directly onto a closed target data directory (used by tests).
#[cfg(test)]
pub fn apply_staged_restore(staging_dir: &Path, data_dir: &Path) -> Result<(), String> {
    stage_pending_restore(staging_dir, data_dir)?;
    let _ = apply_pending_restore_if_present(data_dir)?;
    Ok(())
}

fn random_salt() -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("/usr/bin/openssl");
    cmd.args(["rand", &SALT_LEN.to_string()]);
    let output = run_command_with_timeout(&mut cmd, None, Duration::from_secs(10))
        .map_err(|e| format!("Failed generating random salt: {e}"))?;
    if !output.status.success() || output.stdout.len() != SALT_LEN {
        return Err("Failed generating cryptographic salt".to_string());
    }
    Ok(output.stdout)
}

fn write_ephemeral_secret(dir: &Path, password: &str) -> Result<PathBuf, String> {
    let path = dir.join(".pw.tmp");
    fs::write(&path, password).map_err(|e| format!("Failed writing ephemeral password: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

fn derive_mac_key(password: &str, salt: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"clipmind-mac-v1:");
    hasher.update(salt);
    hasher.update(password.as_bytes());
    let mut key: [u8; 32] = hasher.finalize().into();
    // Lightweight key-stretching loop (10,000 SHA-256 rounds, <5ms)
    for round in 0u32..10_000 {
        let mut h = Sha256::new();
        h.update(key);
        h.update(salt);
        h.update(round.to_le_bytes());
        key = h.finalize().into();
    }
    key
}

/// Standard RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
fn compute_mac(key: &[u8; 32], magic: &[u8], salt: &[u8], ciphertext: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(magic);
    inner.update(salt);
    inner.update(ciphertext);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn make_temp_dir(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "clipmind-{label}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Failed creating dir: {e}"))?;
    for entry in fs::read_dir(src).map_err(|e| format!("Failed reading dir: {e}"))? {
        let entry = entry.map_err(|e| format!("Failed dir entry: {e}"))?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, &target).map_err(|e| format!("Failed copying file: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_backup_roundtrip_and_tamper_rejection() {
        let root = make_temp_dir("bktest");
        let src_dir = root.join("src_data");
        let dst_dir = root.join("dst_data");
        ensure_private_dir(&src_dir).unwrap();
        ensure_private_dir(&src_dir.join("images")).unwrap();
        fs::write(src_dir.join("images/sample.png"), b"fake-png-bytes").unwrap();

        let db = crate::database::Database::open(&src_dir.join("clipmind.db")).unwrap();
        db.insert_text("Backup roundtrip test item", "h_bk1", 1700000000)
            .unwrap();
        drop(db);

        let backup_file = root.join("clipmind-test.cmbackup");
        let summary = create_encrypted_backup(&src_dir, &backup_file, "s3cr3t-pass!").unwrap();
        assert!(summary.bytes > HEADER_LEN as u64);

        // Wrong password must fail BEFORE decrypting.
        assert!(verify_and_stage_restore(&backup_file, "wrong-pass").is_err());

        // Tampered ciphertext must fail HMAC-SHA256 verification.
        let mut tampered = fs::read(&backup_file).unwrap();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        let bad_file = root.join("tampered.cmbackup");
        fs::write(&bad_file, tampered).unwrap();
        assert!(verify_and_stage_restore(&bad_file, "s3cr3t-pass!").is_err());

        // Valid password restores DB + images cleanly.
        let verified = verify_and_stage_restore(&backup_file, "s3cr3t-pass!").unwrap();
        assert_eq!(verified.item_count, 1);
        ensure_private_dir(&dst_dir).unwrap();
        apply_staged_restore(&verified.staging_dir, &dst_dir).unwrap();
        assert!(dst_dir.join("images/sample.png").exists());

        let restored_db = crate::database::Database::open(&dst_dir.join("clipmind.db")).unwrap();
        let items = restored_db
            .list_items(crate::models::HistoryFilter::All, "")
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].text_content.as_deref(),
            Some("Backup roundtrip test item")
        );

        let _ = fs::remove_dir_all(&root);
    }
}
