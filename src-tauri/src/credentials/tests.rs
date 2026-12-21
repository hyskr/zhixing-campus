use super::*;

#[derive(Default)]
struct MockBackend(Mutex<MockState>);

#[derive(Default)]
struct MockState {
    entries: Vault,
    gets: HashMap<String, usize>,
    creates: usize,
    deletes: Vec<String>,
    denied: Option<String>,
    denied_delete: Option<String>,
}

impl SecretBackend for MockBackend {
    fn get(&self, service: &str, id: &str) -> keyring::Result<String> {
        let mut state = self.0.lock().unwrap();
        let name = format!("{service}:{id}");
        *state.gets.entry(name.clone()).or_default() += 1;
        if state.denied.as_ref() == Some(&name) {
            return Err(keyring::Error::PlatformFailure(Box::new(
                std::io::Error::other("cancelled"),
            )));
        }
        state
            .entries
            .get(&name)
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }
    fn create_key(&self, value: &str) -> keyring::Result<()> {
        let mut state = self.0.lock().unwrap();
        state.creates += 1;
        assert_eq!(STANDARD.decode(value).unwrap().len(), 32);
        assert!(state
            .entries
            .insert(format!("{PASSWORD}:{MASTER}"), value.into())
            .is_none());
        Ok(())
    }
    fn delete_legacy(&self, service: &str, id: &str) -> keyring::Result<()> {
        let mut state = self.0.lock().unwrap();
        let name = format!("{service}:{id}");
        assert_ne!(name, format!("{PASSWORD}:{MASTER}"));
        state.deletes.push(name.clone());
        if state.denied_delete.as_ref() == Some(&name) {
            return Err(keyring::Error::NoStorageAccess(Box::new(
                std::io::Error::other("denied"),
            )));
        }
        state
            .entries
            .remove(&name)
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    backend: Arc<MockBackend>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            backend: Arc::default(),
        }
    }
    fn store(&self) -> Store {
        Store::with_backend(
            self.dir.path().join("credentials.json"),
            self.backend.clone(),
        )
    }
    fn state(&self) -> std::sync::MutexGuard<'_, MockState> {
        self.backend.0.lock().unwrap()
    }
    fn counts(&self) -> (usize, usize, usize) {
        let state = self.state();
        (
            state.gets.values().sum(),
            state.creates,
            state.deletes.len(),
        )
    }
    fn vault(&self) -> PathBuf {
        self.dir.path().join("credentials.vault")
    }
    fn legacy_account(&self) -> Store {
        fs::write(
            self.dir.path().join("credentials.json"),
            r#"{"a":{"mode":"keychain","loginMethod":"cas"}}"#,
        )
        .unwrap();
        for service in [PASSWORD, QUICK, NETWORK] {
            self.state()
                .entries
                .insert(format!("{service}:a"), service.into());
        }
        self.store()
    }
}

#[test]
fn vault_key_is_read_once_and_never_rewritten_across_operations() {
    let f = Fixture::new();
    let store = f.store();
    store.put("a", "pass", "keychain", "sso").unwrap();
    let first = f.counts();
    assert_eq!(first.1, 1);
    for _ in 0..3 {
        assert_eq!(store.password("a").unwrap().as_deref(), Some("pass"));
        store.put("a", "pass", "keychain", "sso").unwrap();
        store.put_quick("a", "token").unwrap();
        store.set_network_password("b", "network").unwrap();
        assert_eq!(
            store.network_password("b", false).unwrap().as_deref(),
            Some("network")
        );
    }
    assert_eq!(f.counts(), first);
    let next = f.store();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| assert_eq!(next.quick("a").unwrap().as_deref(), Some("token")));
        }
    });
    next.put("a", "changed", "keychain", "sso").unwrap();
    next.put_quick("a", "new").unwrap();
    next.set_network_password("b", "other").unwrap();
    assert_eq!(f.counts(), (first.0 + 1, 1, 0));
}

#[test]
fn concurrent_stores_share_the_key_and_merge_writes() {
    let f = Fixture::new();
    let gui = f.store();
    let cli = f.store();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for (store, id) in [(&gui, "gui"), (&cli, "cli")] {
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                store.put(id, id, "keychain", "sso").unwrap();
            });
        }
    });
    gui.put_quick("gui", "token").unwrap();
    cli.set_network_password("cli", "net").unwrap();
    let next = f.store();
    for id in ["gui", "cli"] {
        assert!(next.record(id).is_some());
        assert_eq!(next.password(id).unwrap().as_deref(), Some(id));
    }
    assert_eq!(next.quick("gui").unwrap().as_deref(), Some("token"));
    assert_eq!(
        next.network_password("cli", false).unwrap().as_deref(),
        Some("net")
    );
    assert_eq!(f.counts().1, 1);
}

#[test]
fn reauth_with_unchanged_password_skips_keychain_and_disk_write() {
    let f = Fixture::new();
    let store = f.store();
    store.put("a", "test-password", "keychain", "sso").unwrap();
    store.put_quick("a", "quick-token").unwrap();
    store.set_network_password("a", "network-secret").unwrap();
    let data = fs::read(f.vault()).unwrap();
    let time = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    for path in [&store.path, &f.vault()] {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    let first = f.counts();
    let next = f.store();
    let password = next.password("a").unwrap().unwrap();
    next.put("a", &password, "keychain", "sso").unwrap();
    next.put_quick("a", "quick-token").unwrap();
    next.set_network_password("a", "network-secret").unwrap();
    assert_eq!(f.counts(), (first.0 + 1, 1, 0));
    assert_eq!(fs::read(f.vault()).unwrap(), data);
    for path in [&store.path, &f.vault()] {
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), time);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}

#[test]
fn lazy_migration_reads_legacy_entries_once_without_deleting_them() {
    let f = Fixture::new();
    for service in [PASSWORD, QUICK, NETWORK] {
        f.state()
            .entries
            .insert(format!("{service}:a"), service.into());
    }
    let store = f.store();
    for s in [&store, &store, &f.store()] {
        assert_eq!(s.password("a").unwrap().as_deref(), Some(PASSWORD));
        assert_eq!(s.quick("a").unwrap().as_deref(), Some(QUICK));
        assert_eq!(
            s.network_password("a", false).unwrap().as_deref(),
            Some(NETWORK)
        );
    }
    for service in [PASSWORD, QUICK, NETWORK] {
        assert_eq!(f.state().gets[&format!("{service}:a")], 1);
    }
    for _ in 0..3 {
        assert_eq!(store.quick("missing").unwrap(), None);
    }
    assert_eq!(f.state().gets[&format!("{QUICK}:missing")], 1);
    assert_eq!(f.counts().2, 0);
    store.forget("a").unwrap();
    assert_eq!(f.counts().2, 3);
    assert_eq!(f.store().password("a").unwrap(), None);
}

#[test]
fn vault_encryption_tamper_and_wrong_key_fail_closed() {
    let f = Fixture::new();
    let store = f.store();
    store
        .put("a", "sensitive-password", "keychain", "sso")
        .unwrap();
    let data = fs::read(f.vault()).unwrap();
    for path in [&store.path, &f.vault()] {
        assert!(!String::from_utf8_lossy(&fs::read(path).unwrap()).contains("sensitive-password"));
    }
    let mut damaged = data.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(f.vault(), &damaged).unwrap();
    assert!(f.store().password("a").is_err());
    assert!(store.put_quick("a", "changed").is_err());
    assert_eq!(fs::read(f.vault()).unwrap(), damaged);
    fs::write(f.vault(), &data).unwrap();
    let name = format!("{PASSWORD}:{MASTER}");
    f.state()
        .entries
        .insert(name.clone(), STANDARD.encode([0u8; 32]));
    assert!(f.store().password("a").is_err());
    assert!(f.store().put("a", "other", "keychain", "cas").is_err());
    f.state().entries.remove(&name);
    assert!(f.store().set_network_password("a", "network").is_err());
    assert_eq!(fs::read(f.vault()).unwrap(), data);
    assert_eq!(f.counts().1, 1);
    assert_eq!(f.counts().2, 0);
}

#[test]
fn access_denied_does_not_loop_prompting() {
    let f = Fixture::new();
    f.store().put("a", "password", "keychain", "cas").unwrap();
    f.store().set_network_password("a", "network").unwrap();
    f.state().denied = Some(format!("{PASSWORD}:{MASTER}"));
    let store = f.store();
    let first = f.counts();
    assert!(store
        .network_password("a", false)
        .unwrap_err()
        .contains("暂停"));
    for _ in 0..5 {
        assert_eq!(store.network_password("a", false).unwrap(), None);
        assert!(store.password("a").is_err());
        assert!(store.quick("a").is_err());
        assert!(store.put_quick("a", "new").is_err());
    }
    assert_eq!(f.counts(), (first.0 + 1, 1, 0));
    f.state().denied = None;
    assert_eq!(
        store.network_password("a", true).unwrap().as_deref(),
        Some("network")
    );
    assert_eq!(f.counts(), (first.0 + 2, 1, 0));
    f.state().denied = Some(format!("{QUICK}:a"));
    for _ in 0..3 {
        assert!(store.quick("a").is_err());
        let saved = store.password("a").unwrap().unwrap();
        store.put("a", &saved, "keychain", "sso").unwrap();
    }
    assert_eq!(f.state().gets[&format!("{QUICK}:a")], 1);
    assert!(store.network_password("missing", false).is_err());
    assert_eq!(store.network_password("missing", false).unwrap(), None);
    store.set_network_password("missing", "new").unwrap();
    assert_eq!(
        store.network_password("missing", false).unwrap().as_deref(),
        Some("new")
    );
}

#[test]
fn legacy_network_password_is_still_available_to_file_accounts() {
    let f = Fixture::new();
    fs::write(
        f.dir.path().join("credentials.json"),
        r#"{"a":{"mode":"file","loginMethod":"cas","password":"login"}}"#,
    )
    .unwrap();
    f.state()
        .entries
        .insert(format!("{NETWORK}:a"), "legacy-network".into());
    for _ in 0..2 {
        let store = f.store();
        assert_eq!(
            store.network_password("a", false).unwrap().as_deref(),
            Some("legacy-network")
        );
        assert!(!fs::read_to_string(&store.path)
            .unwrap()
            .contains("legacy-network"));
    }
    assert_eq!(f.state().gets[&format!("{NETWORK}:a")], 1);
    assert_eq!(f.counts().2, 0);
}

#[tokio::test]
async fn quick_login_restore_populates_cache_and_failure_does_not_delete_acl() {
    let f = Fixture::new();
    f.store().put_quick("a", "token").unwrap();
    let session = new_session(
        CookieStore::default(),
        "a",
        Arc::default(),
        Arc::new(f.store()),
    )
    .unwrap();
    assert!(
        quick_login::restore_with(&session, async |value| Ok(value == "token"))
            .await
            .unwrap()
    );
    assert_eq!(session.quick.lock().unwrap().as_deref(), Some("token"));
    let first = f.counts();
    let before = fs::read(f.vault()).unwrap();
    assert!(!quick_login::restore_with(&session, async |_| Ok(false))
        .await
        .unwrap());
    assert!(session.quick.lock().unwrap().is_none());
    assert_eq!(session.credentials.quick("a").unwrap(), None);
    assert_eq!(fs::read(f.vault()).unwrap(), before);
    session.credentials.put_quick("a", "replacement").unwrap();
    assert_eq!(
        session.credentials.quick("a").unwrap().as_deref(),
        Some("replacement")
    );
    assert_eq!(f.counts(), first);
    assert_eq!(first.2, 0);
}

#[test]
fn diagnostics_and_unchanged_storage_mode_never_touch_keychain() {
    let f = Fixture::new();
    fs::write(
        f.dir.path().join("credentials.json"),
        r#"{"a":{"mode":"keychain","loginMethod":"sso"}}"#,
    )
    .unwrap();
    let store = f.store();
    assert_eq!(store.diagnostics("a")["ok"], true);
    assert_eq!(store.diagnostics("missing")["ok"], false);
    assert!(!store.change_mode("a", "keychain").unwrap());
    assert_eq!(f.counts(), (0, 0, 0));
}

#[test]
fn file_and_session_modes_remain_compatible() {
    let f = Fixture::new();
    let store = f.store();
    for mode in ["file", "session"] {
        store.put(mode, "password", mode, "cas").unwrap();
        store.put_quick(mode, "token").unwrap();
        store.set_network_password(mode, "network").unwrap();
        assert_eq!(store.password(mode).unwrap().as_deref(), Some("password"));
        assert_eq!(store.quick(mode).unwrap().as_deref(), Some("token"));
        assert_eq!(
            store.network_password(mode, false).unwrap().as_deref(),
            Some("network")
        );
    }
    let next = f.store();
    assert!(next.record("session").is_none());
    assert_eq!(next.password("file").unwrap().as_deref(), Some("password"));
    assert_eq!(next.quick("file").unwrap().as_deref(), Some("token"));
    assert_eq!(
        next.network_password("file", false).unwrap().as_deref(),
        Some("network")
    );
    assert_eq!(f.counts(), (0, 0, 0));
    assert!(next.change_mode("file", "keychain").unwrap());
    assert!(!fs::read_to_string(&next.path).unwrap().contains("token"));
    assert!(next.change_mode("file", "session").unwrap());
    assert_eq!(
        next.network_password("file", false).unwrap().as_deref(),
        Some("network")
    );
    assert!(f.store().record("file").is_none());
    next.forget("file").unwrap();
    assert_eq!(f.store().password("file").unwrap(), None);
}

#[test]
fn failed_metadata_write_leaves_legacy_and_vault_passwords_intact() {
    let f = Fixture::new();
    let store = f.legacy_account();
    assert_eq!(store.password("a").unwrap().as_deref(), Some(PASSWORD));
    let vault = fs::read(f.vault()).unwrap();
    let metadata = fs::read(&store.path).unwrap();
    fs::write(&store.path, b"{").unwrap();
    assert!(store.put("a", "new", "file", "sso").is_err());
    assert!(store.forget("a").is_err());
    assert_eq!(store.mode("a"), "keychain");
    assert_eq!(f.counts().2, 0);
    assert_eq!(f.state().entries[&format!("{PASSWORD}:a")], PASSWORD);
    assert_eq!(fs::read(f.vault()).unwrap(), vault);
    fs::write(&store.path, metadata).unwrap();
    assert_eq!(f.store().password("a").unwrap().as_deref(), Some(PASSWORD));
}

#[test]
fn denied_legacy_deletion_does_not_undo_switch_or_forget() {
    for forget in [false, true] {
        let f = Fixture::new();
        let store = f.legacy_account();
        store.password("a").unwrap();
        let denied = format!("{}:a", if forget { PASSWORD } else { QUICK });
        f.state().denied_delete = Some(denied.clone());
        if forget {
            store.forget("a").unwrap();
            assert!(f.store().record("a").is_none());
            assert_eq!(store.password("a").unwrap(), None);
        } else {
            assert!(store.change_mode("a", "file").unwrap());
            let next = f.store();
            assert_eq!(next.mode("a"), "file");
            assert_eq!(next.password("a").unwrap().as_deref(), Some(PASSWORD));
            assert_eq!(next.quick("a").unwrap().as_deref(), Some(QUICK));
        }
        assert!(store.cache.lock().unwrap().vault.is_empty());
        assert!(Cache::default()
            .decrypt(&*f.backend, &f.vault())
            .unwrap()
            .is_empty());
        assert!(f.state().entries.contains_key(&denied));
        assert!(!f.state().entries.contains_key(&format!("{NETWORK}:a")));
        assert_eq!(f.counts().2, 3);
    }
}

#[test]
fn leaving_legacy_keychain_reads_without_creating_a_vault() {
    for mode in ["file", "session"] {
        let f = Fixture::new();
        let store = f.legacy_account();
        if mode == "file" {
            store.change_mode("a", mode).unwrap();
            assert_eq!(store.password("a").unwrap().as_deref(), Some(PASSWORD));
        } else {
            store.put("a", "manual", mode, "sso").unwrap();
            assert_eq!(store.password("a").unwrap().as_deref(), Some("manual"));
        }
        assert_eq!(store.quick("a").unwrap().as_deref(), Some(QUICK));
        assert_eq!(
            store.network_password("a", false).unwrap().as_deref(),
            Some(NETWORK)
        );
        assert_eq!(f.counts().1, 0);
        assert!(!f.state().gets.contains_key(&format!("{PASSWORD}:{MASTER}")));
        assert!(!f.vault().exists());
    }
}

#[test]
fn manual_login_can_leave_denied_or_corrupt_keychain() {
    for mode in ["file", "session"] {
        for failure in ["legacy", "master", "corrupt"] {
            let f = Fixture::new();
            let old = f.legacy_account();
            if failure == "legacy" {
                f.state().denied = Some(format!("{QUICK}:a"));
            } else {
                old.put("a", "previous", "keychain", "cas").unwrap();
                if failure == "master" {
                    f.state().denied = Some(format!("{PASSWORD}:{MASTER}"));
                } else {
                    fs::write(f.vault(), b"broken").unwrap();
                }
            }
            let before = fs::read(f.vault()).ok();
            let creates = f.counts().1;
            let store = f.store();
            store.put("a", "manual", mode, "sso").unwrap();
            assert_eq!(store.mode("a"), mode);
            assert_eq!(store.password("a").unwrap().as_deref(), Some("manual"));
            assert_eq!(store.quick("a").unwrap(), None);
            assert_eq!(fs::read(f.vault()).ok(), before);
            assert_eq!(f.counts().1, creates);
            if mode == "file" {
                assert_eq!(f.store().password("a").unwrap().as_deref(), Some("manual"));
            } else {
                assert!(f.store().record("a").is_none());
            }
        }
    }
}

#[test]
fn session_network_never_loads_or_migrates_secrets() {
    for other_vault in [false, true] {
        let f = Fixture::new();
        if other_vault {
            f.store().put("other", "pass", "keychain", "cas").unwrap();
        }
        f.state()
            .entries
            .insert(format!("{NETWORK}:a"), "old".into());
        let before = fs::read(f.vault()).ok();
        let counts = f.counts();
        let store = f.store();
        store.put("a", "manual", "session", "sso").unwrap();
        assert!(store.network_password("a", false).is_err());
        assert!(store.network_password("a", true).is_err());
        store.set_network_password("a", "temporary").unwrap();
        assert_eq!(
            store.network_password("a", false).unwrap().as_deref(),
            Some("temporary")
        );
        assert_eq!(fs::read(f.vault()).ok(), before);
        assert_eq!(f.counts(), counts);
    }
}

#[test]
fn file_cleanup_does_not_probe_unrelated_legacy_entries() {
    let f = Fixture::new();
    let store = f.store();
    store.put("a", "login", "file", "cas").unwrap();
    store.set_network_password("a", "new").unwrap();
    store.change_mode("a", "session").unwrap();
    store.put("b", "login", "file", "cas").unwrap();
    store.forget("b").unwrap();
    assert_eq!(f.counts(), (0, 0, 0));

    store.put("other", "pass", "keychain", "sso").unwrap();
    let before = fs::read(f.vault()).unwrap();
    let counts = f.counts();
    let next = f.store();
    next.put("c", "login", "file", "cas").unwrap();
    next.set_network_password("c", "new").unwrap();
    next.forget("c").unwrap();
    // 仅加载一次已有密文库，确认其中没有待清理的上网密码。
    assert_eq!(f.counts(), (counts.0 + 1, counts.1, counts.2));
    assert_eq!(fs::read(f.vault()).unwrap(), before);
}

#[test]
fn file_account_cleans_migrated_network_after_restart() {
    for operation in ["forget", "session", "overwrite"] {
        let f = Fixture::new();
        let old = f.store();
        old.put("a", "login", "file", "sso").unwrap();
        old.put("other", "pass", "keychain", "cas").unwrap();
        let network = format!("{NETWORK}:a");
        f.state().entries.insert(network.clone(), "old".into());
        assert_eq!(
            old.network_password("a", false).unwrap().as_deref(),
            Some("old")
        );
        let store = f.store();
        assert!(store.cache.lock().unwrap().vault.is_empty());
        match operation {
            "forget" => {
                store.forget("a").unwrap();
                assert!(f.store().record("a").is_none());
            }
            "session" => {
                store.change_mode("a", "session").unwrap();
                assert_eq!(
                    store.network_password("a", false).unwrap().as_deref(),
                    Some("old")
                );
                assert!(f.store().record("a").is_none());
            }
            _ => {
                store.set_network_password("a", "new").unwrap();
                assert_eq!(
                    f.store().network_password("a", false).unwrap().as_deref(),
                    Some("new")
                );
            }
        }
        let vault = Cache::default().decrypt(&*f.backend, &f.vault()).unwrap();
        assert!(!vault.contains_key(&network));
        assert_eq!(vault[&format!("{PASSWORD}:other")], "pass");
        assert!(!f.state().entries.contains_key(&network));
        assert_eq!(f.state().deletes, [network]);
    }
}
