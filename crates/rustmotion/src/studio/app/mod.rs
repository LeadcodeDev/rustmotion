mod overlays;
mod root;
pub mod state;
mod window;

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use rustmotion::engine;
use rustmotion::error::Result;
use rustmotion::schema::ResolvedScenario;

use crate::studio::library::{LibraryState, SharedLibrary, WatchMsg};
use crate::studio::scenario::{empty_scenario, Shared, StudioModel, View};

fn default_workspace() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn run_preview(
    scenario: ResolvedScenario,
    input_path: Option<PathBuf>,
    watch: bool,
) -> Result<()> {
    let workspace = workspace_for(&input_path);
    run_preview_root(scenario, None, input_path, workspace, true, watch)
}

pub fn run_preview_with_error(
    initial_error: String,
    input_path: Option<PathBuf>,
    watch: bool,
) -> Result<()> {
    let workspace = workspace_for(&input_path);
    run_preview_root(
        empty_scenario(),
        Some(initial_error),
        input_path,
        workspace,
        true,
        watch,
    )
}

fn workspace_for(input_path: &Option<PathBuf>) -> PathBuf {
    input_path
        .as_ref()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(default_workspace)
}

pub fn run_preview_root(
    scenario: ResolvedScenario,
    initial_error: Option<String>,
    input_path: Option<PathBuf>,
    workspace: PathBuf,
    start_in_editor: bool,
    watch: bool,
) -> Result<()> {
    if !scenario.fonts.is_empty() {
        engine::renderer::load_custom_fonts(&scenario.fonts);
    }

    let shared: Shared = Arc::new(Mutex::new(StudioModel::new(
        scenario,
        initial_error,
        input_path.clone(),
    )));
    let library: SharedLibrary =
        Arc::new(Mutex::new(LibraryState::new(workspace, start_in_editor)));

    spawn_scenario_warmup(shared.clone());

    if watch {
        let tx = spawn_watcher(shared.clone());
        if let Some(p) = input_path.clone() {
            let _ = tx.send(WatchMsg::Retarget(p));
        }
        library.lock().unwrap_or_else(|e| e.into_inner()).watch_tx = Some(tx);
    }

    let view = if start_in_editor {
        View::Editor
    } else {
        View::Library
    };
    let theme_pref = crate::studio::theme::persist::load_theme_pref();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets::new(""))
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.spawn(async move |cx| {
                window::open(shared, library, view, theme_pref, cx);
            })
            .detach();
        });

    Ok(())
}

pub fn spawn_scenario_warmup(shared: Shared) {
    std::thread::spawn(move || {
        let (scenario, fps) = {
            let m = shared.lock().unwrap_or_else(|e| e.into_inner());
            (m.scenario.clone(), m.scenario.video.fps)
        };
        for view in &scenario.views {
            if let Err(icons_unresolved) = engine::prefetch_icons(&view.scenes) {
                eprintln!("Warning: {icons_unresolved}");
            }
            engine::preextract_video_frames(&view.scenes, fps);
        }
        let failures = rustmotion::encode::audio_analysis::analyze_scenario_audio(&scenario);
        let audio_error = (!failures.is_empty()).then(|| {
            failures
                .iter()
                .map(|f| f.to_string())
                .collect::<Vec<_>>()
                .join(" \u{b7} ")
        });

        let mut m = shared.lock().unwrap_or_else(|e| e.into_inner());
        if Arc::ptr_eq(&m.scenario, &scenario) {
            m.audio_error = audio_error;
            m.generation = m.generation.wrapping_add(1);
        }
    });
}

fn canonical_parent(path: &Path) -> Option<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::canonicalize(parent).ok()
}

fn same_file(a: &Path, b: &Path) -> bool {
    a.file_name().is_some()
        && a.file_name() == b.file_name()
        && canonical_parent(a).is_some()
        && canonical_parent(a) == canonical_parent(b)
}

fn event_concerns_file(kind: &notify::EventKind, paths: &[PathBuf], target: &Path) -> bool {
    (kind.is_modify() || kind.is_create()) && paths.iter().any(|p| same_file(p, target))
}

fn watch_directory(file: &Path) -> PathBuf {
    file.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn spawn_watcher(shared: Shared) -> Sender<WatchMsg> {
    use notify::{RecursiveMode, Watcher};
    let (tx, rx) = std::sync::mpsc::channel::<WatchMsg>();
    let notify_tx = tx.clone();
    let target: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    let callback_target = target.clone();
    std::thread::spawn(move || {
        let mut watcher = match notify::recommended_watcher(
            move |res: std::result::Result<notify::Event, notify::Error>| {
                let Ok(event) = res else {
                    return;
                };
                let watched = callback_target.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(file) = watched.as_deref() {
                    if event_concerns_file(&event.kind, &event.paths, file) {
                        let _ = notify_tx.send(WatchMsg::Changed);
                    }
                }
            },
        ) {
            Ok(w) => w,
            Err(_) => return,
        };
        let mut current: Option<PathBuf> = None;
        while let Ok(msg) = rx.recv() {
            match msg {
                WatchMsg::Retarget(p) => {
                    let previous = target.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if let Some(old) = previous {
                        let _ = watcher.unwatch(&watch_directory(&old));
                    }
                    let real_file = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                    let directory = watch_directory(&real_file);
                    *target.lock().unwrap_or_else(|e| e.into_inner()) = Some(real_file);
                    let _ = watcher.watch(&directory, RecursiveMode::NonRecursive);
                    current = Some(p);
                }
                WatchMsg::Changed => {
                    if let Some(p) = current.clone() {
                        let Ok(content) = std::fs::read_to_string(&p) else {
                            continue;
                        };
                        if crate::studio::scenario::is_self_write(
                            &crate::studio::scenario::self_write_slot(),
                            &p,
                            &content,
                        ) {
                            continue;
                        }
                        let (scenario, error) = match rustmotion::loader::load_input(&p) {
                            Ok(s) => (s, None),
                            Err(e) => (
                                crate::studio::scenario::empty_scenario(),
                                Some(e.to_string()),
                            ),
                        };
                        let mut m = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let g = m.generation.wrapping_add(1);
                        *m = StudioModel::new(scenario, error, Some(p.clone()));
                        m.generation = g;
                        drop(m);
                        spawn_scenario_warmup(shared.clone());
                    }
                }
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
    use notify::EventKind;

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rm_watch_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_rename_onto_the_scenario_is_a_change() {
        let dir = scratch_dir("rename");
        let file = dir.join("a.json");
        std::fs::write(&file, "{}").unwrap();
        let kind = EventKind::Modify(ModifyKind::Name(RenameMode::To));
        assert!(event_concerns_file(
            &kind,
            std::slice::from_ref(&file),
            &file
        ));
        let created = EventKind::Create(CreateKind::File);
        assert!(event_concerns_file(
            &created,
            std::slice::from_ref(&file),
            &file
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn events_for_siblings_and_deletions_are_ignored() {
        let dir = scratch_dir("ignore");
        let file = dir.join("a.json");
        let sibling = dir.join(".a.json.1.0.tmp");
        std::fs::write(&file, "{}").unwrap();
        std::fs::write(&sibling, "{}").unwrap();
        let modify = EventKind::Modify(ModifyKind::Any);
        assert!(!event_concerns_file(&modify, &[sibling], &file));
        let removed = EventKind::Remove(RemoveKind::File);
        assert!(!event_concerns_file(
            &removed,
            std::slice::from_ref(&file),
            &file
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_name_in_another_directory_is_not_the_scenario() {
        let dir = scratch_dir("elsewhere");
        let other = dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let file = dir.join("a.json");
        std::fs::write(&file, "{}").unwrap();
        std::fs::write(other.join("a.json"), "{}").unwrap();
        let modify = EventKind::Modify(ModifyKind::Any);
        assert!(!event_concerns_file(
            &modify,
            &[other.join("a.json")],
            &file
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_differently_spelled_path_to_the_same_directory_matches() {
        let dir = scratch_dir("spelling");
        let file = dir.join("a.json");
        std::fs::write(&file, "{}").unwrap();
        let canonical = std::fs::canonicalize(&file).unwrap();
        let detoured = dir.join(".").join("a.json");
        let modify = EventKind::Modify(ModifyKind::Any);
        assert!(event_concerns_file(&modify, &[canonical], &detoured));
        assert!(event_concerns_file(&modify, &[detoured], &file));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_watched_directory_of_a_bare_file_name_is_the_current_one() {
        assert_eq!(watch_directory(Path::new("a.json")), PathBuf::from("."));
        assert_eq!(watch_directory(Path::new("/w/a.json")), PathBuf::from("/w"));
    }
}
