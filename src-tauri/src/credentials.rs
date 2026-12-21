// 参考来源：文件／钥匙串／不持久化三种凭据保存方式的功能设计。
// https://github.com/fish2lab/bjtu-cli/blob/8a39d48d326ac195360c3564c9576d8a067aad03/Sources/bjtu/Core/CredentialStore.swift
// 本项目以 Rust keyring 和按账号记录实现，未移植 Swift 钥匙串封装。
use super::*;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io::Write, path::Path};

const PASSWORD: &str = "cn.zhixing.bjtu";
const QUICK: &str = "cn.zhixing.bjtu.quick";
const NETWORK: &str = "cn.zhixing.bjtu.network";
const MASTER: &str = "vault-key";
const VERSION: &[u8] = b"ZXC\x01";
const DENIED: &str = "系统凭据库访问被拒绝或不可用，请手动登录或重连后重试";
const INVALID: &str = "本机凭据库损坏或密钥不匹配，未覆盖原文件";

trait SecretBackend: Send + Sync {
    fn get(&self, service: &str, id: &str) -> keyring::Result<String>;
    fn create_key(&self, value: &str) -> keyring::Result<()>;
    fn delete_legacy(&self, service: &str, id: &str) -> keyring::Result<()>;
}

struct SystemBackend;
impl SecretBackend for SystemBackend {
    fn get(&self, service: &str, id: &str) -> keyring::Result<String> {
        keyring::Entry::new(service, id)?.get_password()
    }
    fn create_key(&self, value: &str) -> keyring::Result<()> {
        keyring::Entry::new(PASSWORD, MASTER)?.set_password(value)
    }
    fn delete_legacy(&self, service: &str, id: &str) -> keyring::Result<()> {
        keyring::Entry::new(service, id)?.delete_credential()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub mode: String,
    pub login_method: String,
    pub password: Option<String>,
    pub quick: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

impl Record {
    fn new(mode: &str) -> Self {
        Self {
            mode: mode.into(),
            login_method: "cas".into(),
            password: None,
            quick: None,
            network: None,
        }
    }
}

type Vault = HashMap<String, String>;
#[derive(Default)]
enum MasterKey {
    #[default]
    Unloaded,
    Loaded(aead::LessSafeKey),
    AccessDenied,
}

#[derive(Default)]
struct Cache {
    key: MasterKey,
    vault: Vault,
    missing: HashSet<String>,
    denied: HashSet<String>,
    invalid_quick: HashSet<String>,
    paused_network: HashSet<String>,
}

fn access_denied(error: &keyring::Error) -> bool {
    // macOS 的用户取消和授权失败都由 keyring 封装为 PlatformFailure。
    matches!(
        error,
        keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_)
    )
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "无法生成安全随机数")?;
    Ok(bytes)
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o600));
    }
    let mut temp = builder.tempfile_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(data).map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

impl Cache {
    fn retry(&mut self, id: &str) {
        if matches!(self.key, MasterKey::AccessDenied) {
            self.key = MasterKey::Unloaded;
        }
        for service in [PASSWORD, QUICK, NETWORK] {
            self.denied.remove(&format!("{service}:{id}"));
        }
    }

    // 调用者持有跨进程锁。已有密文时绝不补建密钥。
    fn key(
        &mut self,
        backend: &dyn SecretBackend,
        exists: bool,
    ) -> Result<&aead::LessSafeKey, String> {
        if matches!(self.key, MasterKey::Unloaded) {
            let result = match backend.get(PASSWORD, MASTER) {
                Err(keyring::Error::NoEntry) if !exists => {
                    let encoded = STANDARD.encode(random::<32>()?);
                    match backend.get(PASSWORD, MASTER) {
                        Err(keyring::Error::NoEntry) => {
                            backend.create_key(&encoded).map(|_| encoded)
                        }
                        result => result,
                    }
                }
                result => result,
            };
            let encoded = match result {
                Ok(encoded) => encoded,
                Err(keyring::Error::NoEntry) => {
                    return Err("本机凭据库缺少主密钥，未覆盖原文件".into())
                }
                Err(e) if access_denied(&e) => {
                    self.key = MasterKey::AccessDenied;
                    return Err(DENIED.into());
                }
                Err(e) => return Err(e.to_string()),
            };
            let bytes = STANDARD.decode(encoded).map_err(|_| INVALID)?;
            let key = aead::UnboundKey::new(&aead::AES_256_GCM, &bytes).map_err(|_| INVALID)?;
            self.key = MasterKey::Loaded(aead::LessSafeKey::new(key));
        }
        match &self.key {
            MasterKey::Loaded(key) => Ok(key),
            _ => Err(DENIED.into()),
        }
    }

    fn decrypt(&mut self, backend: &dyn SecretBackend, path: &Path) -> Result<Vault, String> {
        let mut bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vault::new()),
            Err(e) => return Err(e.to_string()),
        };
        if !bytes.starts_with(VERSION) {
            return Err(INVALID.into());
        }
        let body = &mut bytes[VERSION.len()..];
        let (nonce, encrypted) = body.split_at_mut_checked(12).ok_or(INVALID)?;
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| INVALID)?;
        let data = self
            .key(backend, true)?
            .open_in_place(nonce, aead::Aad::from(VERSION), encrypted)
            .map_err(|_| INVALID)?;
        serde_json::from_slice(data).map_err(|_| INVALID.into())
    }

    fn encrypt(
        &mut self,
        backend: &dyn SecretBackend,
        path: &Path,
        vault: &Vault,
    ) -> Result<(), String> {
        let mut data = serde_json::to_vec(vault).map_err(|e| e.to_string())?;
        let nonce = random::<12>()?;
        self.key(backend, false)?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(VERSION),
                &mut data,
            )
            .map_err(|_| "加密本机凭据失败")?;
        atomic_write(path, &[VERSION, &nonce, &data].concat())
    }
}

pub struct Store {
    pub records: Mutex<HashMap<String, Record>>,
    pub path: PathBuf,
    backend: Arc<dyn SecretBackend>,
    cache: Mutex<Cache>,
}

impl Default for Store {
    fn default() -> Self {
        Self::load(PathBuf::new())
    }
}

impl Store {
    pub fn load(path: PathBuf) -> Self {
        Self::with_backend(path, Arc::new(SystemBackend))
    }

    fn with_backend(path: PathBuf, backend: Arc<dyn SecretBackend>) -> Self {
        let records = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            records: Mutex::new(records),
            path,
            backend,
            cache: Mutex::default(),
        }
    }

    // CLI 的 --data-dir 也共享同一条系统密钥，锁必须按用户共享。
    fn lock(&self) -> Result<Option<fs::File>, String> {
        if self.path.as_os_str().is_empty() {
            return Ok(None);
        }
        #[cfg(any(test, target_os = "android"))]
        let directory = self.path.parent().unwrap().to_path_buf();
        #[cfg(not(any(test, target_os = "android")))]
        let directory = cli_install::default_data_directory()?;
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let lock = fs::File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(directory.join("credentials.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        Ok(Some(lock))
    }

    // 在锁内重读并合并，避免 GUI 与 CLI 交替保存时丢掉其他账号。
    fn save_record(&self, id: &str, record: Option<Record>) -> Result<(), String> {
        let mut records = self.records.lock().unwrap();
        if records.get(id) == record.as_ref() {
            return Ok(());
        }
        if !self.path.as_os_str().is_empty() {
            let mut rows: HashMap<String, Record> = match fs::read(&self.path) {
                Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string())?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
                Err(e) => return Err(e.to_string()),
            };
            let saved = record.as_ref().filter(|r| r.mode != "session");
            if rows.get(id) != saved {
                if let Some(r) = saved {
                    rows.insert(id.into(), r.clone());
                } else {
                    rows.remove(id);
                }
                atomic_write(
                    &self.path,
                    &serde_json::to_vec_pretty(&rows).map_err(|e| e.to_string())?,
                )?;
            }
        }
        if let Some(r) = record {
            records.insert(id.into(), r);
        } else {
            records.remove(id);
        }
        Ok(())
    }

    fn record(&self, id: &str) -> Option<Record> {
        self.records.lock().unwrap().get(id).cloned()
    }
    pub fn mode(&self, id: &str) -> String {
        self.record(id)
            .map(|r| r.mode)
            .unwrap_or_else(|| "keychain".into())
    }

    fn update_vault(
        &self,
        cache: &mut Cache,
        change: impl FnOnce(&mut Vault),
    ) -> Result<(), String> {
        let path = self.path.with_extension("vault");
        let current = cache.decrypt(&*self.backend, &path)?;
        let mut next = current.clone();
        change(&mut next);
        if next != current {
            cache.encrypt(&*self.backend, &path, &next)?;
        }
        cache.vault = next;
        Ok(())
    }

    fn get(&self, cache: &mut Cache, service: &str, id: &str) -> Result<Option<String>, String> {
        if service == PASSWORD && id == MASTER {
            return Err("无效的校园账号".into());
        }
        if service == QUICK && cache.invalid_quick.contains(id) {
            return Ok(None);
        }
        if let Some(r) = self.record(id).filter(|r| r.mode != "keychain") {
            match service {
                PASSWORD => return Ok(r.password),
                QUICK => return Ok(r.quick),
                NETWORK if r.mode == "session" || r.network.is_some() => return Ok(r.network),
                // 旧版校园网密码独立存放，即使是文件账号也可能已有加密凭据。
                _ => (),
            }
        }
        let name = format!("{service}:{id}");
        if let Some(value) = cache.vault.get(&name) {
            return Ok(Some(value.clone()));
        }
        if cache.missing.contains(&name) || self.path.as_os_str().is_empty() {
            return Ok(None);
        }
        if cache.denied.contains(&name) || matches!(cache.key, MasterKey::AccessDenied) {
            return Err(DENIED.into());
        }
        let _lock = self.lock()?;
        let path = self.path.with_extension("vault");
        cache.vault = cache.decrypt(&*self.backend, &path)?;
        if let Some(value) = cache.vault.get(&name) {
            return Ok(Some(value.clone()));
        }
        let Some(value) = self.read_legacy(cache, service, id)? else {
            return Ok(None);
        };
        let mut next = cache.vault.clone();
        next.insert(name, value.clone());
        cache.encrypt(&*self.backend, &path, &next)?;
        cache.vault = next;
        Ok(Some(value))
    }

    fn read_legacy(
        &self,
        cache: &mut Cache,
        service: &str,
        id: &str,
    ) -> Result<Option<String>, String> {
        let name = format!("{service}:{id}");
        if cache.missing.contains(&name) || (service == PASSWORD && id == MASTER) {
            return Ok(None);
        }
        if cache.denied.contains(&name) {
            return Err(DENIED.into());
        }
        match self.backend.get(service, id) {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => {
                cache.missing.insert(name);
                Ok(None)
            }
            Err(e) if access_denied(&e) => {
                cache.denied.insert(name);
                Err(DENIED.into())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn password(&self, id: &str) -> Result<Option<String>, String> {
        self.get(&mut self.cache.lock().unwrap(), PASSWORD, id)
    }
    pub fn quick(&self, id: &str) -> Result<Option<String>, String> {
        self.get(&mut self.cache.lock().unwrap(), QUICK, id)
    }

    fn clear_keychain(
        &self,
        cache: &mut Cache,
        id: &str,
        mut replacement: Option<Record>,
    ) -> Result<(), String> {
        let path = self.path.with_extension("vault");
        let previous = self.record(id);
        let file = previous.as_ref().is_some_and(|r| r.mode == "file");
        let services: &[&str] = if file {
            &[NETWORK]
        } else {
            &[PASSWORD, QUICK, NETWORK]
        };
        let mut vault = if path.is_file() {
            match cache.decrypt(&*self.backend, &path) {
                Ok(vault) => vault,
                // 手输密码足以切出系统凭据库。无法验证的密文保持原样。
                Err(_) if file || replacement.as_ref().is_some_and(|r| r.password.is_some()) => {
                    self.save_record(id, replacement)?;
                    for service in services {
                        cache.vault.remove(&format!("{service}:{id}"));
                    }
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        } else {
            Vault::new()
        };
        // 文件账号只清理确实迁移过的校园网密码，不探测其他旧条目。
        if file && !vault.contains_key(&format!("{NETWORK}:{id}")) {
            self.save_record(id, replacement)?;
            cache.vault = vault;
            return Ok(());
        }
        if let Some(row) = &mut replacement {
            // 切换模式只读取原值，不走会创建主密钥的懒迁移路径。
            let keep_quick = !file && !cache.invalid_quick.contains(id);
            let mut read = |service| match vault.get(&format!("{service}:{id}")) {
                Some(value) => Ok(Some(value.clone())),
                None => self.read_legacy(cache, service, id),
            };
            if row.password.is_none() {
                row.password = Some(read(PASSWORD)?.ok_or("请先重新登录，再选择保存方式")?);
            }
            if keep_quick {
                row.quick = read(QUICK).unwrap_or_default();
            }
            if row.network.is_none() {
                row.network = read(NETWORK).unwrap_or_default();
            }
        }
        let mut changed = false;
        for service in services {
            changed |= vault.remove(&format!("{service}:{id}")).is_some();
        }
        let forgetting = replacement.is_none();
        self.save_record(id, replacement)?;
        if changed {
            if let Err(error) = cache.encrypt(&*self.backend, &path, &vault) {
                if forgetting {
                    self.save_record(id, previous)?;
                    return Err(error);
                }
                cache.vault = vault;
                return Ok(());
            }
        }
        cache.vault = vault;
        // 旧条目无法回滚，等本地变更成功再尽力清理。拒绝删除不影响新记录。
        for &service in services {
            let name = format!("{service}:{id}");
            if (service == PASSWORD && id == MASTER)
                || cache.denied.contains(&name)
                || cache.missing.contains(&name)
            {
                continue;
            }
            let _ = self.backend.delete_legacy(service, id);
            // 即便系统拒绝删除，本次进程也不再迁回已清理的旧凭据。
            cache.missing.insert(name);
        }
        Ok(())
    }

    pub fn put(&self, id: &str, password: &str, mode: &str, method: &str) -> Result<(), String> {
        let mut cache = self.cache.lock().unwrap();
        // 静默续期复用已读取的密码，不应重置其他凭据的拒绝状态。
        let previous = self.record(id);
        if let Some(r) = previous.as_ref().filter(|r| r.mode == mode) {
            let saved = if mode == "keychain" {
                cache.vault.get(&format!("{PASSWORD}:{id}"))
            } else {
                r.password.as_ref()
            };
            if saved.is_some_and(|value| value == password) {
                return Ok(());
            }
        }
        cache.retry(id);
        let mut row = previous.unwrap_or_else(|| {
            let known = [PASSWORD, QUICK, NETWORK]
                .iter()
                .any(|s| cache.vault.contains_key(&format!("{s}:{id}")));
            Record::new(if known { "keychain" } else { mode })
        });
        row.password = Some(password.into());
        row.login_method = method.into();
        self.save_login(&mut cache, id, row, mode)
    }

    fn save_login(
        &self,
        cache: &mut Cache,
        id: &str,
        mut row: Record,
        mode: &str,
    ) -> Result<(), String> {
        if !["keychain", "file", "session"].contains(&mode) {
            return Err("未知凭据保存方式".into());
        }
        let cleanup = row.mode == "keychain" || (row.mode == "file" && mode == "session");
        row.mode = mode.into();
        let _lock = self.lock()?;
        if mode == "keychain" {
            let password = row.password.take().ok_or("请先重新登录，再选择保存方式")?;
            self.update_vault(cache, |vault| {
                vault.insert(format!("{PASSWORD}:{id}"), password);
                if let Some(token) = row.quick.take() {
                    vault.insert(format!("{QUICK}:{id}"), token);
                }
                if let Some(network) = row.network.take() {
                    vault.insert(format!("{NETWORK}:{id}"), network);
                }
            })?;
        } else if cleanup {
            return self.clear_keychain(cache, id, Some(row));
        }
        self.save_record(id, Some(row))
    }

    fn put_extra(
        &self,
        cache: &mut Cache,
        service: &str,
        id: &str,
        value: &str,
    ) -> Result<(), String> {
        if self.mode(id) == "keychain"
            && cache
                .vault
                .get(&format!("{service}:{id}"))
                .is_some_and(|v| v == value)
        {
            return Ok(());
        }
        let _lock = self.lock()?;
        if let Some(mut row) = self.record(id).filter(|r| r.mode != "keychain") {
            if service == QUICK {
                row.quick = Some(value.into());
            } else {
                if row.network.as_deref() == Some(value) {
                    return Ok(());
                }
                row.network = Some(value.into());
                if row.mode == "file" {
                    return self.clear_keychain(cache, id, Some(row));
                }
            }
            self.save_record(id, Some(row))
        } else {
            self.update_vault(cache, |vault| {
                vault.insert(format!("{service}:{id}"), value.into());
            })
        }
    }

    pub fn put_quick(&self, id: &str, token: &str) -> Result<(), String> {
        let mut cache = self.cache.lock().unwrap();
        self.put_extra(&mut cache, QUICK, id, token)?;
        cache.invalid_quick.remove(id);
        Ok(())
    }

    pub fn invalidate_quick(&self, id: &str) {
        let mut cache = self.cache.lock().unwrap();
        cache.invalid_quick.insert(id.into());
        cache.vault.remove(&format!("{QUICK}:{id}"));
        if let Some(row) = self.records.lock().unwrap().get_mut(id) {
            row.quick = None;
        }
    }

    pub fn set_network_password(&self, id: &str, value: &str) -> Result<(), String> {
        let mut cache = self.cache.lock().unwrap();
        cache.retry(id);
        self.put_extra(&mut cache, NETWORK, id, value)?;
        cache.paused_network.remove(id);
        Ok(())
    }

    // 后台只报告一次凭据错误，手动连接或重新保存后才恢复。
    pub fn network_password(&self, id: &str, manual: bool) -> Result<Option<String>, String> {
        let mut cache = self.cache.lock().unwrap();
        if manual {
            cache.retry(id);
            cache.missing.remove(&format!("{NETWORK}:{id}"));
            cache.paused_network.remove(id);
        } else if cache.paused_network.contains(id) {
            return Ok(None);
        }
        let password = if id.trim().is_empty() {
            Err("请先填写校园网上网账号".into())
        } else {
            self.get(&mut cache, NETWORK, id)
                .and_then(|v| v.ok_or_else(|| "请先保存校园网上网密码".to_string()))
        };
        match password {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                cache.paused_network.insert(id.into());
                Err(format!("{error}，自动重连已暂停，请手动连接或重新保存密码"))
            }
        }
    }

    pub fn forget(&self, id: &str) -> Result<(), String> {
        let mut cache = self.cache.lock().unwrap();
        cache.retry(id);
        let _lock = self.lock()?;
        if self.mode(id) != "session" {
            self.clear_keychain(&mut cache, id, None)?;
        } else {
            self.save_record(id, None)?;
        }
        cache.invalid_quick.remove(id);
        Ok(())
    }

    fn change_mode(&self, id: &str, mode: &str) -> Result<bool, String> {
        let mut cache = self.cache.lock().unwrap();
        let row = self.record(id).unwrap_or_else(|| Record::new("keychain"));
        if row.mode == mode {
            return Ok(false);
        }
        cache.retry(id);
        self.save_login(&mut cache, id, row, mode)?;
        Ok(true)
    }

    pub fn diagnostics(&self, id: &str) -> Value {
        let cache = self.cache.lock().unwrap();
        let name = format!("{PASSWORD}:{id}");
        let (ok, detail) = match self.record(id) {
            Some(r) if r.mode != "keychain" => {
                (r.password.is_some(), format!("保存方式：{}", r.mode))
            }
            _ if cache.vault.contains_key(&name) => (true, "系统凭据库（已加载）".into()),
            _ if matches!(cache.key, MasterKey::AccessDenied) || cache.denied.contains(&name) => {
                (false, DENIED.into())
            }
            None => (false, "尚未配置登录凭据".into()),
            _ if cache.missing.contains(&name) => (false, "未找到已保存的密码".into()),
            _ => (true, "已配置为系统凭据库（按需读取）".into()),
        };
        json!({"id":"credentials","name":"登录凭据","ok":ok,"detail":detail})
    }
}

#[tauri::command]
pub fn credential_info(username: String, state: tauri::State<'_, CampusState>) -> Value {
    let r = state.credentials.record(&username);
    json!({"mode":r.as_ref().map(|r|r.mode.as_str()).unwrap_or("keychain"),"loginMethod":r.as_ref().map(|r|r.login_method.as_str()).unwrap_or("cas"),"hasPassword":r.as_ref().map(|_|true),"file":state.credentials.path.to_string_lossy()})
}
#[tauri::command]
pub async fn change_credential_storage(
    username: String,
    mode: String,
    state: tauri::State<'_, CampusState>,
) -> Result<(), String> {
    valid_username(&username)?;
    if state.credentials.change_mode(&username, &mode)? && mode == "session" {
        let _ = fs::remove_file(state.directory.join(format!("{username}.cookies.json")));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
