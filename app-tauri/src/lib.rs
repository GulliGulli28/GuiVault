//! L'application GuiVault (`docs/APP.md`) : l'interface web embarquée
//! (`web/app`, construite dans `web/dist-app`), et l'hôte du coffre local
//! qu'elle appelle (`web/app/src/tauriHost.ts`).
//!
//! L'hôte ne fait que passer les opérations à `guivault_local::rpc` : il ne
//! voit que des blobs, comme le serveur — la crypto est dans l'interface.
//! Deux exceptions, au bureau : l'agent SSH (`ssh_agent`) et Windows Hello
//! (`hello.rs`), à qui l'interface confie des clés.
//! Le mode « serveur » de l'app n'a pas besoin de lui : l'interface parle
//! au serveur en HTTP, comme dans un navigateur (CORS ouvert sur l'API).
//!
//! Une bibliothèque pour Android (`docs/ANDROID.md`) : `main.rs` au bureau,
//! `mobile_entry_point` sur mobile. Ce qui n'existe qu'au bureau (zone de
//! notification, raccourci global, instance unique, démarrage automatique,
//! mises à jour) est sous `cfg(desktop)` ; la bulle (`bubble.rs`), le
//! déverrouillage biométrique (`biometric.rs`), le remplissage
//! automatique (`autofill.rs`) et les archives de coffre (`coffre_file.rs`)
//! sous Android.

#[cfg(target_os = "android")]
mod autofill;
mod autotype;
#[cfg(target_os = "android")]
mod biometric;
mod browser;
#[cfg(target_os = "android")]
mod bubble;
mod clipboard;
#[cfg(target_os = "android")]
mod coffre_file;
#[cfg(desktop)]
mod hello;
mod native_host;
#[cfg(desktop)]
mod site_fetch;
#[cfg(target_os = "android")]
mod site_fetch_android;
#[cfg(desktop)]
mod ssh_agent;
mod system;
mod tray;

use guivault_local::{LocalVault, NewCoffre};
use serde_json::Value;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
#[cfg(desktop)]
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

/// Le coffre ouvert, un à la fois. `LocalVault` ne garde que son chemin :
/// on le clone pour travailler hors du verrou.
#[derive(Default)]
struct Coffre(Mutex<Option<LocalVault>>);

impl Coffre {
    fn set(&self, v: Option<LocalVault>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = v;
    }

    fn get(&self) -> Result<LocalVault, Value> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| error(guivault_local::Error::new(409, "local_closed", "aucun coffre ouvert")))
    }
}

/// Une erreur comme le serveur la rendrait, avec son statut :
/// `localHost.ts` en refait une `ApiError`.
fn error(e: guivault_local::Error) -> Value {
    let mut body = e.body();
    body["status"] = e.status.into();
    body
}

/// Le disque, hors du fil de l'interface.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, Value> + Send + 'static) -> Result<T, Value> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| error(guivault_local::Error::new(500, "local_io", e.to_string())))?
}

#[tauri::command]
async fn local_create(state: State<'_, Coffre>, path: String, coffre: Value) -> Result<(), Value> {
    let new: NewCoffre = serde_json::from_value(coffre)
        .map_err(|e| error(guivault_local::Error::bad_request("invalid_request", e.to_string())))?;
    let known = path.clone();
    let vault = blocking(move || LocalVault::create(path, new).map_err(error)).await?;
    native_host::remember(&known);
    state.set(Some(vault));
    Ok(())
}

#[tauri::command]
async fn local_open(state: State<'_, Coffre>, path: String) -> Result<(), Value> {
    let known = path.clone();
    let vault = blocking(move || LocalVault::open(path).map_err(error)).await?;
    native_host::remember(&known);
    state.set(Some(vault));
    Ok(())
}

/// Les sauvegardes d'un coffre (`guivault_local::backups`) — sans
/// l'ouvrir : c'est aussi le recours d'un coffre devenu illisible.
#[tauri::command]
async fn local_backups(path: String) -> Result<Vec<guivault_local::BackupInfo>, Value> {
    blocking(move || guivault_local::backups(std::path::Path::new(&path)).map_err(error)).await
}

/// Une sauvegarde devient un nouveau coffre dans `dest` ; rien n'est écrasé.
#[tauri::command]
async fn local_restore_backup(path: String, name: String, dest: String) -> Result<(), Value> {
    blocking(move || {
        guivault_local::restore_backup(std::path::Path::new(&path), &name, std::path::Path::new(&dest)).map_err(error)
    })
    .await
}

#[tauri::command]
fn local_close(state: State<'_, Coffre>) {
    state.set(None);
}

#[tauri::command]
async fn local_call(state: State<'_, Coffre>, op: String, args: Value) -> Result<Value, Value> {
    let vault = state.get()?;
    blocking(move || guivault_local::rpc::call(&vault, &op, &args).map_err(error)).await
}

// ─── Le pair : un second coffre, ouvert à côté ───────────────────────────────

/// Un second coffre ouvert en même temps que celui de la session — la copie
/// avec laquelle on le synchronise (`web/src/lib/coffreSync.ts`). Jamais le
/// même dossier : le pair est refusé s'il est le coffre ouvert.
#[derive(Default)]
struct Peer(Coffre);

#[tauri::command]
async fn peer_open(state: State<'_, Peer>, open: State<'_, Coffre>, path: String) -> Result<(), Value> {
    let current = open.get().ok().map(|v| v.dir().to_path_buf());
    let vault = blocking(move || {
        let same = |a: &std::path::Path| {
            let b = std::path::Path::new(&path);
            a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
        };
        if current.as_deref().is_some_and(same) {
            return Err(error(guivault_local::Error::bad_request(
                "local_same_coffre",
                "c'est le coffre ouvert : choisissez sa copie",
            )));
        }
        LocalVault::open(path).map_err(error)
    })
    .await?;
    state.0.set(Some(vault));
    Ok(())
}

#[tauri::command]
fn peer_close(state: State<'_, Peer>) {
    state.0.set(None);
}

#[tauri::command]
async fn peer_call(state: State<'_, Peer>, op: String, args: Value) -> Result<Value, Value> {
    let vault = state.0.get()?;
    blocking(move || guivault_local::rpc::call(&vault, &op, &args).map_err(error)).await
}

// ─── Mobile ──────────────────────────────────────────────────────────────────

/// L'interface demande où elle tourne : sur mobile, pas de boîte de
/// dialogue de dossiers — les coffres vivent dans le dossier de l'app.
#[tauri::command]
fn app_mobile() -> bool {
    cfg!(mobile)
}

/// Le dossier des coffres sur mobile : les données privées de l'app
/// (`files/coffres` sous Android), créé au besoin.
#[tauri::command]
fn local_dir(app: AppHandle) -> Result<String, Value> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| error(guivault_local::Error::new(500, "local_io", e.to_string())))?
        .join("coffres");
    std::fs::create_dir_all(&dir).map_err(|e| error(guivault_local::Error::new(500, "local_io", e.to_string())))?;
    Ok(dir.to_string_lossy().into_owned())
}

/// Les coffres de ce dossier : un sous-dossier qui a un `coffre.json`.
#[tauri::command]
async fn local_list(dir: String) -> Result<Vec<String>, Value> {
    blocking(move || {
        let entries =
            std::fs::read_dir(&dir).map_err(|e| error(guivault_local::Error::new(500, "local_io", e.to_string())))?;
        let mut out: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.join("coffre.json").is_file())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        out.sort();
        Ok(out)
    })
    .await
}

// ─── Fichier clé ─────────────────────────────────────────────────────────────

/// Écrit le fichier clé que l'interface vient de créer
/// (`web/src/lib/keyFile.ts`) là où la boîte « Enregistrer sous » l'a mis :
/// `0600`, et seulement un fichier clé XML de KeePass — la commande n'écrit
/// rien d'autre. Bureau seulement (`web/app/src/keyFileBridge.ts`).
#[cfg(desktop)]
#[tauri::command]
async fn key_file_save(path: String, data: Vec<u8>) -> Result<(), Value> {
    let xml = std::str::from_utf8(&data).unwrap_or_default();
    if data.len() > 4096 || !xml.starts_with("<?xml") || !xml.contains("<KeyFile>") {
        return Err(io_error("ce n'est pas un fichier clé"));
    }
    blocking(move || {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&path).map_err(io_error)?;
        f.write_all(&data).and_then(|_| f.sync_all()).map_err(io_error)
    })
    .await
}

// ─── Archives de coffre (`src/coffre_file.rs`) ───────────────────────────────

fn io_error(e: impl std::fmt::Display) -> Value {
    error(guivault_local::Error::new(500, "local_io", e.to_string()))
}

/// Un dossier neuf dans le cache de l'app (`kind/<horodatage>`) : c'est là,
/// et seulement là, que les archives se font et se défont.
fn scratch(app: &AppHandle, kind: &str) -> Result<std::path::PathBuf, Value> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(io_error)?
        .join(kind)
        .join(nanos.to_string());
    std::fs::create_dir_all(&dir).map_err(io_error)?;
    Ok(dir)
}

/// La copie du coffre `path` à archiver (`CoffreFilePlugin.save`, qui
/// l'efface ensuite) : un dossier du même nom dans le cache, sans les
/// sauvegardes (`guivault_local::export_coffre`).
#[tauri::command]
async fn local_export_snapshot(app: AppHandle, path: String) -> Result<String, Value> {
    let src = std::path::PathBuf::from(&path);
    let name = src
        .file_name()
        .map(|n| n.to_os_string())
        .ok_or_else(|| io_error("chemin de coffre invalide"))?;
    let dest = scratch(&app, "export")?.join(name);
    let out = dest.to_string_lossy().into_owned();
    blocking(move || guivault_local::export_coffre(&src, &dest).map_err(error)).await?;
    Ok(out)
}

/// Le dossier vide où `CoffreFilePlugin.pick` décompresse une archive.
#[tauri::command]
fn local_staging(app: AppHandle) -> Result<String, Value> {
    Ok(scratch(&app, "import")?.to_string_lossy().into_owned())
}

/// L'archive décompressée dans `staging` devient le coffre `dest` ; le
/// dossier temporaire est effacé quoi qu'il arrive. Le coffre est à la racine
/// de l'archive ou dans son seul dossier. Si l'appareil a déjà ce coffre (même
/// identifiant), la copie en reçoit un autre.
#[tauri::command]
async fn local_import(app: AppHandle, staging: String, dest: String) -> Result<(), Value> {
    let cache = app.path().app_cache_dir().map_err(io_error)?.join("import");
    blocking(move || {
        let staging = std::path::PathBuf::from(staging);
        // Seulement ce que `local_staging` a donné : jamais effacer ailleurs.
        if !staging.starts_with(&cache) {
            return Err(io_error("dossier d'import inattendu"));
        }
        let result = (|| {
            let root = if staging.join(guivault_local::FILE_NAME).is_file() {
                staging.clone()
            } else {
                let dirs: Vec<_> = std::fs::read_dir(&staging)
                    .map_err(io_error)?
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.join(guivault_local::FILE_NAME).is_file())
                    .collect();
                match dirs.as_slice() {
                    [one] => one.clone(),
                    _ => {
                        return Err(error(guivault_local::Error::bad_request(
                            "local_not_found",
                            "cette archive ne contient pas un coffre (coffre.json)",
                        )));
                    }
                }
            };
            let dest = std::path::PathBuf::from(&dest);
            let id = guivault_local::coffre_id(&root).map_err(error)?;
            let siblings = dest.parent().and_then(|d| std::fs::read_dir(d).ok());
            let known = siblings.into_iter().flatten().filter_map(|e| e.ok()).any(|e| {
                e.path().join(guivault_local::FILE_NAME).is_file()
                    && guivault_local::coffre_id(&e.path()).ok() == Some(id)
            });
            guivault_local::import_coffre(&root, &dest, known).map_err(error)
        })();
        let _ = std::fs::remove_dir_all(&staging);
        result
    })
    .await
}

// ─── Saisie automatique (`src/autotype.rs`) ─────────────────────────────────

/// Le raccourci global en place, pour le rendre si le suivant est refusé.
#[derive(Default)]
struct Hotkey(Mutex<Option<String>>);

fn autotype_error(e: autotype::Error) -> Value {
    serde_json::to_value(e).unwrap_or(Value::Null)
}

/// Le handle de la fenêtre de GuiVault, pour ne jamais s'y taper soi-même.
fn own_handle(window: &WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        window.hwnd().ok().map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

#[tauri::command]
fn autotype_available() -> bool {
    cfg!(windows)
}

/// Pose le raccourci global (`""` le retire). Pressé, il note la fenêtre au
/// premier plan **à cet instant** et la confie à l'interface
/// (`autotype-request`), qui choisit quoi y taper.
#[cfg(desktop)]
#[tauri::command]
fn autotype_set_hotkey(app: AppHandle, state: State<'_, Hotkey>, accelerator: String) -> Result<(), Value> {
    if !cfg!(windows) {
        return Err(autotype_error(autotype::Error::new(
            "autotype_unsupported",
            "La saisie automatique n'existe encore que sous Windows.",
        )));
    }
    let gs = app.global_shortcut();
    let mut current = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = current.take() {
        let _ = gs.unregister(old.as_str());
    }
    let accelerator = accelerator.trim().to_string();
    if accelerator.is_empty() {
        return Ok(());
    }
    let register = |accel: &str| {
        gs.on_shortcut(accel, |app, _shortcut, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            let own = app.get_webview_window("main").and_then(|w| own_handle(&w));
            let Some(fg) = autotype::foreground() else { return };
            // Pressé dans GuiVault lui-même : rien à taper.
            if own.is_some_and(|o| o.to_string() == fg.target) {
                return;
            }
            let _ = app.emit_to("main", "autotype-request", fg);
        })
    };
    match register(&accelerator) {
        Ok(()) => {
            *current = Some(accelerator);
            Ok(())
        }
        Err(e) => Err(autotype_error(autotype::Error::new(
            "autotype_hotkey",
            format!("Raccourci « {accelerator} » refusé : {e}. Il est peut-être déjà pris par une autre application."),
        ))),
    }
}

#[cfg(mobile)]
#[tauri::command]
fn autotype_set_hotkey(accelerator: String) -> Result<(), Value> {
    let _ = accelerator;
    Err(autotype_error(autotype::Error::new(
        "autotype_unsupported",
        "La saisie automatique n'existe pas sur mobile.",
    )))
}

/// Tape `actions` (résolues par `lib/autotype.ts`) dans `target`, ou dans
/// la fenêtre d'avant GuiVault. Le texte est effacé de la mémoire ensuite,
/// quoi qu'il arrive.
#[cfg(desktop)]
#[tauri::command]
async fn autotype_type(window: WebviewWindow, actions: Value, target: Option<String>) -> Result<(), Value> {
    let mut actions: Vec<autotype::Action> = serde_json::from_value(actions)
        .map_err(|e| autotype_error(autotype::Error::new("invalid_request", e.to_string())))?;
    let own = own_handle(&window);
    tauri::async_runtime::spawn_blocking(move || {
        let minimize = || {
            let _ = window.minimize();
        };
        let r = autotype::type_actions(target.as_deref(), own, &minimize, &actions);
        autotype::wipe(&mut actions);
        r.map_err(autotype_error)
    })
    .await
    .map_err(|e| autotype_error(autotype::Error::new("autotype_failed", e.to_string())))?
}

/// Le handle de la fenêtre de GuiVault : une cible pour les tests de bout en
/// bout (`web/app/e2e`), qui tapent dans l'application elle-même plutôt que
/// dans une fenêtre de la personne qui les lance.
#[cfg(desktop)]
#[tauri::command]
fn autotype_self_target(window: WebviewWindow) -> Option<String> {
    own_handle(&window).map(|h| h.to_string())
}

// ─── Presse-papiers (`src/clipboard.rs`) ────────────────────────────────────

#[tauri::command]
fn clipboard_native() -> bool {
    cfg!(windows)
}

/// Copie un secret hors de l'historique Windows et du presse-papiers cloud,
/// et l'efface à l'échéance s'il est encore là.
#[tauri::command]
async fn clipboard_copy_secret(window: WebviewWindow, mut text: String, clear_after_ms: u64) -> Result<(), String> {
    let owner = own_handle(&window).unwrap_or(0);
    tauri::async_runtime::spawn_blocking(move || {
        let r = clipboard::copy_secret(owner, &text, clear_after_ms);
        zeroize::Zeroize::zeroize(&mut text);
        r
    })
    .await
    .map_err(|e| e.to_string())?
}

// ─── Système (`src/system.rs`) ───────────────────────────────────────────────

/// L'inactivité de tout l'ordinateur, en millisecondes ; `null` hors Windows.
#[tauri::command]
fn system_idle_ms() -> Option<u64> {
    system::idle_ms()
}

// ─── Zone de notification (`src/tray.rs`) ────────────────────────────────────

/// Démarré par la session (démarrage automatique) : directement dans la zone
/// de notification, sans fenêtre.
const START_MINIMIZED: &str = "--minimized";

#[tauri::command]
fn app_tray_available() -> bool {
    tray::available()
}

#[tauri::command]
fn app_set_close_to_tray(state: State<'_, tray::CloseToTray>, enabled: bool) {
    state.0.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// Démarrer avec la session : `enabled` le pose ou le retire ; rend l'état.
#[cfg(desktop)]
#[tauri::command]
fn app_autostart(app: AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    match enabled {
        Some(true) => launcher.enable().map_err(|e| e.to_string())?,
        Some(false) => launcher.disable().map_err(|e| e.to_string())?,
        None => {}
    }
    launcher.is_enabled().map_err(|e| e.to_string())
}

// ─── Extension de navigateur (`src/native_host.rs`, `src/browser.rs`) ────────

/// Inscrire l'hôte natif auprès des navigateurs (`enabled`), ou l'en
/// retirer ; rend l'état.
#[tauri::command]
fn app_browser_integration(enabled: Option<bool>) -> Result<bool, String> {
    match enabled {
        Some(true) => browser::enable()?,
        Some(false) => browser::disable()?,
        None => {}
    }
    Ok(browser::enabled())
}

// ─── Mises à jour ───────────────────────────────────────────────────────────

/// La version qu'annonce la release (`latest.json`), quelle qu'elle soit —
/// pour dire « à jour » ou « GitHub annonce encore une version plus
/// ancienne ». Jamais proposée à l'installation : on ne lit que son numéro.
#[cfg(desktop)]
#[tauri::command]
async fn app_update_advertised(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app
        .updater_builder()
        .version_comparator(|_current, _remote| true)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(updater.check().await.map_err(|e| e.to_string())?.map(|u| u.version))
}

/// Comment l'application a été installée — le marqueur que le bundler de
/// Tauri pose dans l'exécutable de chaque installeur. L'updater s'en sert
/// pour choisir l'entrée `windows-x86_64-msi` ou `-nsis` de `latest.json`.
#[cfg(desktop)]
#[tauri::command]
fn app_installer() -> Option<&'static str> {
    use tauri::utils::{config::BundleType, platform::bundle_type};
    match bundle_type()? {
        BundleType::Msi => Some("msi"),
        BundleType::Nsis => Some("nsis"),
        _ => None,
    }
}

/// Les arguments que wry passe d'office à WebView2 (et qu'en remplacer
/// effacerait).
#[cfg(windows)]
const WEBVIEW2_DEFAULT_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

/// La fenêtre principale, créée ici plutôt que d'office (`create: false`
/// dans `tauri.conf.json`) pour une seule raison : sous Windows, quand
/// `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` est posée — c'est ainsi que
/// msedgedriver demande le port de débogage aux tests de bout en bout —,
/// elle est reprise dans les arguments passés à WebView2 par l'API.
/// WebView2 l'applique d'ordinaire de lui-même, mais pas dans un processus
/// administrateur (le runner Windows de GitHub) : la session WebDriver n'y
/// trouvait jamais son port. Sans la variable, rien ne change.
fn create_main_window(app: &tauri::App) -> tauri::Result<()> {
    let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") else {
        return Ok(());
    };
    #[allow(unused_mut)]
    let mut config = config.clone();
    #[cfg(windows)]
    if let Some(extra) = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        config.additional_browser_args = Some(format!("{WEBVIEW2_DEFAULT_ARGS} {extra}"));
    }
    tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?.build()?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Lancé par un navigateur : l'hôte natif de l'extension, sans fenêtre ni
    // Tauri — et sans passer par l'instance unique.
    #[cfg(desktop)]
    if native_host::invoked(&std::env::args().collect::<Vec<_>>()) {
        native_host::run();
        return;
    }
    let builder = tauri::Builder::default();
    // En premier : une seconde instance ne fait que ramener la fenêtre de la
    // première, et s'arrête.
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main(app)
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![START_MINIMIZED]),
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build());
    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(bubble::init())
        .plugin(biometric::init())
        .plugin(autofill::init())
        .plugin(coffre_file::init())
        .plugin(site_fetch_android::init());
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Coffre::default())
        .manage(Peer::default())
        .manage(Hotkey::default())
        .manage(tray::CloseToTray::default());
    #[cfg(desktop)]
    let builder = builder.manage(ssh_agent::SshAgent::default());
    #[cfg(desktop)]
    let builder = builder.invoke_handler(tauri::generate_handler![
        app_mobile,
        local_dir,
        local_list,
        local_create,
        local_open,
        local_close,
        local_call,
        peer_open,
        peer_close,
        peer_call,
        local_backups,
        local_restore_backup,
        local_export_snapshot,
        local_staging,
        local_import,
        key_file_save,
        autotype_available,
        autotype_set_hotkey,
        autotype_type,
        autotype_self_target,
        clipboard_native,
        clipboard_copy_secret,
        system_idle_ms,
        app_tray_available,
        app_set_close_to_tray,
        app_autostart,
        app_browser_integration,
        app_update_advertised,
        app_installer,
        ssh_agent::ssh_agent_start,
        ssh_agent::ssh_agent_stop,
        ssh_agent::ssh_agent_status,
        ssh_agent::ssh_agent_set_keys,
        ssh_agent::ssh_agent_answer,
        hello::hello_status,
        hello::hello_state,
        hello::hello_enable,
        hello::hello_unlock,
        hello::hello_touch,
        hello::hello_disable,
        site_fetch::site_fetch
    ]);
    // Mobile : le coffre local ; le reste répond « indisponible » (l'interface
    // ne le propose pas).
    #[cfg(mobile)]
    let builder = builder.invoke_handler(tauri::generate_handler![
        app_mobile,
        local_dir,
        local_list,
        local_create,
        local_open,
        local_close,
        local_call,
        peer_open,
        peer_close,
        peer_call,
        local_backups,
        local_restore_backup,
        local_export_snapshot,
        local_staging,
        local_import,
        autotype_available,
        autotype_set_hotkey,
        clipboard_native,
        system_idle_ms,
        app_tray_available
    ]);
    builder
        .setup(|app| {
            if let Err(e) = tray::install(app.handle()) {
                eprintln!("zone de notification indisponible : {e}");
            }
            create_main_window(app)?;
            if let Some(w) = app.get_webview_window("main") {
                system::watch(app.handle(), &w);
                // La fenêtre part cachée (`tauri.conf.json`) : montrée ici,
                // sauf au démarrage de session.
                if !std::env::args().any(|a| a == START_MINIMIZED) || !tray::available() {
                    let _ = w.show();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Fermer la fenêtre la range dans la zone de notification, si on
            // l'a voulu et qu'il y en a une ; l'interface le sait (« zone »)
            // pour verrouiller si on l'a demandé à la réduction.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
                && tray::available()
                && window.state::<tray::CloseToTray>().get()
            {
                api.prevent_close();
                let _ = window.hide();
                let _ = window.emit_to("main", system::LOCK_EVENT, "zone");
            }
        })
        .run(tauri::generate_context!())
        .expect("échec du lancement de GuiVault");
}
