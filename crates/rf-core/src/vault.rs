//! EasyVault prototype using the `age` encryption library (`vault-age` feature).
//!
//! Security notice (VA-01/VA-06): this is an opt-in prototype. Independent
//! security review is required before enabling production use.
//!
//! Layout on disk:
//! - `<root>/objects/<opaque-id>.age` (encrypted file contents)
//! - `<root>/manifest.gen-<N>.age` (encrypted manifest holding virtual paths,
//!   sizes, timestamps and object IDs — filenames are never stored in plaintext)
//! - `<root>/current.json` (only the current manifest generation number)

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use age::secrecy::SecretString;
use serde::{Deserialize, Serialize};

/// Independent security review has not yet been completed for production use.
pub const PRODUCTION_REVIEW_COMPLETE: bool = false;
pub const VAULT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEntry {
    pub object_id: String,
    /// Original virtual path inside the vault (encrypted inside the manifest).
    pub virtual_path: String,
    pub size: u64,
    pub modified_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultManifest {
    pub schema_version: u32,
    pub generation: u64,
    pub entries: Vec<VaultEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct VaultPointer {
    schema_version: u32,
    generation: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("vault is locked")]
    Locked,
    #[error("invalid passphrase or corrupted vault data")]
    AuthOrCorrupt,
    #[error("unsupported vault schema version {0}")]
    UnsupportedVersion(u32),
    #[error("object not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("codec error: {0}")]
    Codec(String),
}

fn encrypt_bytes(passphrase: &SecretString, plaintext: &[u8]) -> Result<Vec<u8>, VaultError> {
    let encryptor = age::Encryptor::with_user_passphrase(passphrase.clone());
    let mut out = Vec::new();
    let mut writer = encryptor.wrap_output(&mut out).map_err(|_| VaultError::AuthOrCorrupt)?;
    writer.write_all(plaintext).map_err(VaultError::Io)?;
    writer.finish().map_err(|_| VaultError::AuthOrCorrupt)?;
    Ok(out)
}

fn decrypt_bytes(passphrase: &SecretString, ciphertext: &[u8]) -> Result<Vec<u8>, VaultError> {
    let decryptor = age::Decryptor::new(ciphertext).map_err(|_| VaultError::AuthOrCorrupt)?;
    let identity = age::scrypt::Identity::new(passphrase.clone());
    let mut reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|_| VaultError::AuthOrCorrupt)?;
    let mut out = Vec::new();
    reader.read_to_end(&mut out).map_err(|_| VaultError::AuthOrCorrupt)?;
    Ok(out)
}

fn next_opaque_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // Opaque hex identifier with no filename characters or directory hints.
    format!("{ts:032x}{n:016x}")
}

/// Returns whether `path` resides inside a vault container directory so normal
/// search, OCR, Timeline, thumbnails, Pack and Sync exclude it.
pub fn is_vault_container_path(path: &Path) -> bool {
    path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s.ends_with(".easyvault")
    })
}

/// Handle to an unlocked or locked `age`-encrypted vault container.
pub struct AgeVault {
    root: PathBuf,
    passphrase: Option<SecretString>,
    manifest: Option<VaultManifest>,
    session_generation: u64,
}

impl AgeVault {
    fn pointer_path(root: &Path) -> PathBuf {
        root.join("current.json")
    }

    fn manifest_path(root: &Path, gen_num: u64) -> PathBuf {
        root.join(format!("manifest.gen-{gen_num}.age"))
    }

    fn object_path(root: &Path, object_id: &str) -> PathBuf {
        root.join("objects").join(format!("{object_id}.age"))
    }

    /// Creates a new empty vault at `root` from a plain owned passphrase string,
    /// keeping the `age` type encapsulated inside `rf-core`.
    pub fn create_with_passphrase(root: impl Into<PathBuf>, passphrase: String) -> Result<Self, VaultError> {
        Self::create(root, SecretString::from(passphrase))
    }

    /// Unlocks an existing vault from a plain owned passphrase string,
    /// keeping the `age` type encapsulated inside `rf-core`.
    pub fn unlock_with_passphrase(root: impl Into<PathBuf>, passphrase: String) -> Result<Self, VaultError> {
        Self::unlock(root, SecretString::from(passphrase))
    }

    /// Creates a new empty vault at `root` and leaves it unlocked.
    pub fn create(root: impl Into<PathBuf>, passphrase: SecretString) -> Result<Self, VaultError> {
        let root = root.into();
        fs::create_dir_all(root.join("objects"))?;
        let manifest = VaultManifest { schema_version: VAULT_SCHEMA_VERSION, generation: 1, entries: Vec::new() };
        Self::write_manifest(&root, &passphrase, &manifest)?;
        Ok(Self { root, passphrase: Some(passphrase), manifest: Some(manifest), session_generation: 1 })
    }

    /// Opens and unlocks an existing vault, verifying the encrypted manifest.
    pub fn unlock(root: impl Into<PathBuf>, passphrase: SecretString) -> Result<Self, VaultError> {
        let root = root.into();
        let ptr_text = fs::read_to_string(Self::pointer_path(&root))?;
        let ptr: VaultPointer = serde_json::from_str(&ptr_text).map_err(|e| VaultError::Codec(e.to_string()))?;
        if ptr.schema_version > VAULT_SCHEMA_VERSION {
            return Err(VaultError::UnsupportedVersion(ptr.schema_version));
        }
        let ct = fs::read(Self::manifest_path(&root, ptr.generation))?;
        let pt = decrypt_bytes(&passphrase, &ct)?;
        let manifest: VaultManifest = serde_json::from_slice(&pt).map_err(|_| VaultError::AuthOrCorrupt)?;
        if manifest.schema_version > VAULT_SCHEMA_VERSION {
            return Err(VaultError::UnsupportedVersion(manifest.schema_version));
        }
        Ok(Self { root, passphrase: Some(passphrase), manifest: Some(manifest), session_generation: ptr.generation })
    }

    /// Opens and unlocks an existing vault using an enrolled post-quantum-hybrid
    /// `age::pq::Identity` recovery credential (for example, if the passphrase is lost).
    pub fn unlock_with_recovery(root: impl Into<PathBuf>, recovery_identity: &age::pq::Identity) -> Result<Self, VaultError> {
        let root = root.into();
        let ptr_text = fs::read_to_string(Self::pointer_path(&root))?;
        let ptr: VaultPointer = serde_json::from_str(&ptr_text).map_err(|e| VaultError::Codec(e.to_string()))?;
        if ptr.schema_version > VAULT_SCHEMA_VERSION {
            return Err(VaultError::UnsupportedVersion(ptr.schema_version));
        }
        let wrapped_key = fs::read(root.join("recovery.key.age"))?;
        let decryptor = age::Decryptor::new(&wrapped_key[..]).map_err(|_| VaultError::AuthOrCorrupt)?;
        let mut reader = decryptor
            .decrypt(std::iter::once(recovery_identity as &dyn age::Identity))
            .map_err(|_| VaultError::AuthOrCorrupt)?;
        let mut pass_text = String::new();
        reader.read_to_string(&mut pass_text).map_err(|_| VaultError::AuthOrCorrupt)?;
        Self::unlock(root, SecretString::from(pass_text))
    }

    /// Enrolls a separately stored `age::pq::Recipient` recovery credential so
    /// the vault can be recovered if the passphrase is lost (never stores plaintext passwords).
    pub fn enroll_recovery(&self, recipient: &age::pq::Recipient) -> Result<(), VaultError> {
        use age::secrecy::ExposeSecret as _;
        let pass = self.passphrase.as_ref().ok_or(VaultError::Locked)?;
        let encryptor = age::Encryptor::with_recipients(std::iter::once(recipient as &dyn age::Recipient))
            .map_err(|_| VaultError::AuthOrCorrupt)?;
        let mut out = Vec::new();
        let mut writer = encryptor.wrap_output(&mut out).map_err(|_| VaultError::AuthOrCorrupt)?;
        writer.write_all(pass.expose_secret().as_bytes()).map_err(VaultError::Io)?;
        writer.finish().map_err(|_| VaultError::AuthOrCorrupt)?;
        let path = self.root.join("recovery.key.age");
        let tmp = path.with_extension("age.tmp");
        fs::write(&tmp, &out)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Locks the vault: drops passphrase and decrypted manifest, and advances
    /// session generation so older callers see `VaultError::Locked`.
    pub fn lock(&mut self) {
        self.passphrase = None;
        self.manifest = None;
        self.session_generation = self.session_generation.wrapping_add(1);
    }

    pub fn is_unlocked(&self) -> bool {
        self.passphrase.is_some() && self.manifest.is_some()
    }

    pub fn session_generation(&self) -> u64 {
        self.session_generation
    }

    pub fn list_entries(&self) -> Result<&[VaultEntry], VaultError> {
        Ok(&self.manifest.as_ref().ok_or(VaultError::Locked)?.entries)
    }

    /// Encrypts `bytes` to a staged opaque object file, verifies decryption,
    /// writes a new manifest generation, verifies it, and publishes `current.json`
    /// while retaining the previous verified manifest generation.
    pub fn import_bytes(&mut self, virtual_path: impl Into<String>, bytes: &[u8], modified_ms: i64) -> Result<VaultEntry, VaultError> {
        let pass = self.passphrase.as_ref().ok_or(VaultError::Locked)?.clone();
        let current = self.manifest.as_ref().ok_or(VaultError::Locked)?.clone();
        let object_id = next_opaque_id();
        let obj_path = Self::object_path(&self.root, &object_id);
        let obj_tmp = obj_path.with_extension("age.tmp");

        let ciphertext = encrypt_bytes(&pass, bytes)?;
        fs::write(&obj_tmp, &ciphertext)?;
        // Verify staged ciphertext can be decrypted before committing manifest.
        let check = decrypt_bytes(&pass, &fs::read(&obj_tmp)?)?;
        if check != bytes {
            let _ = fs::remove_file(&obj_tmp);
            return Err(VaultError::AuthOrCorrupt);
        }
        fs::rename(&obj_tmp, &obj_path)?;

        let entry = VaultEntry {
            object_id,
            virtual_path: virtual_path.into(),
            size: bytes.len() as u64,
            modified_ms,
        };
        let mut next = current;
        next.generation += 1;
        next.entries.push(entry.clone());
        Self::write_manifest(&self.root, &pass, &next)?;
        self.manifest = Some(next);
        Ok(entry)
    }

    /// Decrypts and returns the bytes for `object_id`.
    pub fn read_object(&self, object_id: &str) -> Result<Vec<u8>, VaultError> {
        let pass = self.passphrase.as_ref().ok_or(VaultError::Locked)?;
        let manifest = self.manifest.as_ref().ok_or(VaultError::Locked)?;
        if !manifest.entries.iter().any(|e| e.object_id == object_id) {
            return Err(VaultError::NotFound(object_id.to_string()));
        }
        let ct = fs::read(Self::object_path(&self.root, object_id))?;
        decrypt_bytes(pass, &ct)
    }

    /// Verifies that every encrypted object listed in the unlocked manifest
    /// decrypts cleanly and matches its recorded plaintext size, without
    /// writing any plaintext to disk (VA-04).
    pub fn verify_all_objects(&self) -> Result<usize, VaultError> {
        let pass = self.passphrase.as_ref().ok_or(VaultError::Locked)?;
        let manifest = self.manifest.as_ref().ok_or(VaultError::Locked)?;
        let mut checked = 0usize;
        for entry in &manifest.entries {
            let ct = fs::read(Self::object_path(&self.root, &entry.object_id))?;
            let pt = decrypt_bytes(pass, &ct)?;
            if pt.len() as u64 != entry.size {
                return Err(VaultError::AuthOrCorrupt);
            }
            checked += 1;
        }
        Ok(checked)
    }

    fn write_manifest(root: &Path, pass: &SecretString, manifest: &VaultManifest) -> Result<(), VaultError> {
        let json = serde_json::to_vec(manifest).map_err(|e| VaultError::Codec(e.to_string()))?;
        let ct = encrypt_bytes(pass, &json)?;
        let path = Self::manifest_path(root, manifest.generation);
        let tmp = path.with_extension("age.tmp");
        fs::write(&tmp, &ct)?;
        let verify = decrypt_bytes(pass, &fs::read(&tmp)?)?;
        if verify != json {
            let _ = fs::remove_file(&tmp);
            return Err(VaultError::AuthOrCorrupt);
        }
        fs::rename(&tmp, &path)?;

        let ptr = VaultPointer { schema_version: manifest.schema_version, generation: manifest.generation };
        let ptr_path = Self::pointer_path(root);
        let ptr_tmp = ptr_path.with_extension("json.tmp");
        fs::write(&ptr_tmp, serde_json::to_vec(&ptr).map_err(|e| VaultError::Codec(e.to_string()))?)?;
        fs::rename(&ptr_tmp, &ptr_path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_encrypts_contents_and_filenames_and_rejects_wrong_key_or_tampering() {
        let dir = std::env::temp_dir().join(format!("rf-vault-test-{}.easyvault", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pass = SecretString::from("correct horse battery staple".to_string());
        let wrong = SecretString::from("wrong passphrase".to_string());

        let mut vault = AgeVault::create(&dir, pass.clone()).expect("create vault");
        let marker_name = "SUPER_SECRET_MARKER_FILENAME_9876.pdf";
        let marker_body = b"CONFIDENTIAL_PLAINTEXT_PAYLOAD_XYZ";
        let entry = vault.import_bytes(marker_name, marker_body, 1_000).expect("import bytes");
        vault.lock();
        assert!(!vault.is_unlocked());
        assert!(matches!(vault.list_entries(), Err(VaultError::Locked)));

        // Inspect all files on disk: no plaintext filename or content marker may exist.
        for file in [dir.join("current.json"), dir.join("manifest.gen-2.age"), dir.join("objects").join(format!("{}.age", entry.object_id))] {
            let raw = fs::read(&file).unwrap();
            let raw_str = String::from_utf8_lossy(&raw);
            assert!(!raw_str.contains(marker_name), "plaintext filename leaked in {:?}", file);
            assert!(!raw_str.contains("CONFIDENTIAL_PLAINTEXT_PAYLOAD_XYZ"), "plaintext content leaked in {:?}", file);
        }
        assert!(is_vault_container_path(&dir.join("objects").join("abc.age")));

        // Wrong passphrase must fail.
        assert!(matches!(AgeVault::unlock(&dir, wrong), Err(VaultError::AuthOrCorrupt)));

        // Right passphrase decrypts and restores identically.
        let reopened = AgeVault::unlock(&dir, pass.clone()).expect("unlock vault");
        assert_eq!(reopened.list_entries().unwrap()[0].virtual_path, marker_name);
        assert_eq!(reopened.read_object(&entry.object_id).unwrap(), marker_body);

        // Tampering with object ciphertext must fail decryption.
        let obj_path = dir.join("objects").join(format!("{}.age", entry.object_id));
        let mut ct = fs::read(&obj_path).unwrap();
        let last = ct.len() - 1;
        ct[last] ^= 0xFF;
        fs::write(&obj_path, ct).unwrap();
        assert!(matches!(reopened.read_object(&entry.object_id), Err(VaultError::AuthOrCorrupt)));

        // Truncated manifest must fail unlock.
        let manifest_path = dir.join("manifest.gen-2.age");
        fs::write(&manifest_path, b"truncated").unwrap();
        assert!(matches!(AgeVault::unlock(&dir, pass), Err(VaultError::AuthOrCorrupt)));

        assert!(!PRODUCTION_REVIEW_COMPLETE, "production review flag must stay false until reviewed");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_credential_unlocks_vault_without_passphrase() {
        let dir = std::env::temp_dir().join(format!("rf-vault-recovery-{}.easyvault", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pass = SecretString::from("original passphrase".to_string());
        let recovery = age::pq::Identity::generate();
        let wrong_recovery = age::pq::Identity::generate();

        let mut vault = AgeVault::create(&dir, pass).expect("create vault");
        vault.enroll_recovery(&recovery.to_public()).expect("enroll recovery");
        let entry = vault.import_bytes("thesis.pdf", b"important thesis data", 2_000).expect("import");
        vault.lock();

        assert!(matches!(AgeVault::unlock_with_recovery(&dir, &wrong_recovery), Err(VaultError::AuthOrCorrupt)));
        let recovered = AgeVault::unlock_with_recovery(&dir, &recovery).expect("unlock via recovery");
        assert_eq!(recovered.read_object(&entry.object_id).unwrap(), b"important thesis data");
        assert_eq!(recovered.verify_all_objects().unwrap(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn vault_backup_copied_to_clean_directory_verifies_all_objects() {
        let src = std::env::temp_dir().join(format!("rf-vault-src-{}.easyvault", std::process::id()));
        let dst = std::env::temp_dir().join(format!("rf-vault-clean-{}.easyvault", std::process::id()));
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
        let pass = SecretString::from("clean restore pass".to_string());
        let mut vault = AgeVault::create(&src, pass.clone()).unwrap();
        let e1 = vault.import_bytes("a/one.txt", b"first", 10).unwrap();
        let e2 = vault.import_bytes("b/two.txt", b"second", 20).unwrap();
        vault.lock();

        fs::create_dir_all(dst.join("objects")).unwrap();
        fs::copy(src.join("current.json"), dst.join("current.json")).unwrap();
        fs::copy(src.join("manifest.gen-3.age"), dst.join("manifest.gen-3.age")).unwrap();
        fs::copy(src.join("objects").join(format!("{}.age", e1.object_id)), dst.join("objects").join(format!("{}.age", e1.object_id))).unwrap();
        fs::copy(src.join("objects").join(format!("{}.age", e2.object_id)), dst.join("objects").join(format!("{}.age", e2.object_id))).unwrap();

        let restored = AgeVault::unlock(&dst, pass).unwrap();
        assert_eq!(restored.verify_all_objects().unwrap(), 2);
        assert_eq!(restored.read_object(&e1.object_id).unwrap(), b"first");
        assert_eq!(restored.read_object(&e2.object_id).unwrap(), b"second");
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }
}
