//! Update detection and self-upgrade from the static release manifest this fork publishes on its own
//! GitHub Releases (see `.github/workflows/release.yml`).
//!
//! [`self_update`]'s **manifest** backend drives the whole flow: read `latest.json`, compare its
//! semver against this build's `CARGO_PKG_VERSION`, download the portable archive for the running
//! target, verify its sha256 and replace the running executable in place. Detection runs once shortly
//! after launch; a newer release surfaces an update button in the titlebar, and 关于 offers the same
//! check plus a manual install.
//!
//! The asset names produced by the release workflow must contain the running platform tag (see
//! [`PLATFORM`]), otherwise `self_update` cannot pick the right download. The macOS archives carry an
//! app bundle rather than a bare executable, so installing one picks between `self_update`'s two
//! layouts — see [`configure_macos_layout`].

use super::options::{section_label, settings_card};
use super::toolbar::{GITHUB_URL, open_in_browser};
use super::*;
use gpui_kit::base::SelectableText;
use std::io::Read as _;
use std::time::Duration;

/// The newest release's assets. `releases/latest/download/<file>` is a plain redirect — not the REST
/// API, so checking never consumes GitHub's 60/hour quota. Only this fork's releases are ever read:
/// a build of the original project would replace the fork's features.
macro_rules! latest_asset {
    ($file:literal) => {
        concat!(
            "https://github.com/CamiloGato/rustgrid/releases/latest/download/",
            $file
        )
    };
}
const MANIFEST: &str = latest_asset!("latest.json");
/// The release's own notes, in the changelog's format.
const RELEASE_NOTES: &str = latest_asset!("CHANGELOG.md");

/// How long a manifest fetch may take.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(10);

/// The executable's base name. `self_update` appends the platform suffix (`.exe` on Windows) and
/// uses the result both to select the asset and to find the binary inside the archive.
const BIN_NAME: &str = "RustGrid";

/// The remote servers an installation can carry beside the executable (see `docs/remote-ssh.md`).
#[cfg(not(target_os = "macos"))]
const SERVER_NAMES: [&str; 2] = [
    "rustgrid-server-linux-x86_64",
    "rustgrid-server-linux-aarch64",
];

/// The macOS app bundle inside the macOS archives (see `packaging/macos`).
#[cfg(target_os = "macos")]
const APP_BUNDLE: &str = "RustGrid.app";

/// This build's version, from the workspace `Cargo.toml`. It is compared against the release tag
/// (with its leading `v` stripped) to decide whether an update exists.
pub(super) const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The platform tag this build downloads. It is a plain substring of the asset names minted by
/// `.github/workflows/release.yml` (e.g. `RustGrid-0.0.1-windows-x64.zip`); `self_update` matches
/// assets by substring, so any stable tag works — it need not be a Rust target triple.
pub(super) const PLATFORM: &str = if cfg!(target_os = "windows") {
    if cfg!(target_arch = "x86_64") {
        "windows-x64"
    } else {
        "windows-arm64"
    }
} else if cfg!(target_os = "macos") {
    if cfg!(target_arch = "x86_64") {
        "macos-x64"
    } else {
        "macos-arm64"
    }
} else if cfg!(target_arch = "x86_64") {
    "linux-x64"
} else {
    "linux-arm64"
};

/// macOS only: point the updater at the right member of the macOS archive.
///
/// macOS releases ship `RustGrid.app` (see `packaging/macos`), while the Windows/Linux archives hold
/// the bare executable at their root. Running from inside a bundle, the **whole bundle** is swapped
/// through `self_update`'s bundle mode, so the Info.plist and the icon are replaced together with
/// the binary instead of going stale against it. A bare `RustGrid` file has no `.app` to swap, so it
/// extracts the executable from inside the archive instead.
#[cfg(target_os = "macos")]
fn configure_macos_layout(builder: &mut self_update::backends::manifest::UpdateBuilder) {
    if running_from_app_bundle() {
        builder.bundle_path_in_archive(APP_BUNDLE);
    } else {
        builder.bin_path_in_archive(format!("{APP_BUNDLE}/Contents/MacOS/{BIN_NAME}"));
    }
}

/// Whether this executable lives inside a `.app` bundle. Bundle mode resolves its install path from
/// the nearest `.app` ancestor of `current_exe()`, so this is exactly the condition under which it
/// can be used.
#[cfg(target_os = "macos")]
fn running_from_app_bundle() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    exe.ancestors().any(|path| {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
    })
}

/// The state of the update check / install, driving the titlebar button and the 关于 page.
#[derive(Clone, Default)]
pub(super) enum UpdateStatus {
    /// No check has run yet.
    #[default]
    Idle,
    /// A check is in flight.
    Checking,
    /// The running version is the newest release.
    UpToDate,
    /// A newer release exists; its version is in `AppView::update_version`.
    Available,
    /// The newer release is downloading / being installed.
    Downloading,
    /// Installed; the process is about to relaunch.
    Installed,
    /// The check or install failed (the message is shown in 关于).
    Failed(String),
}

impl UpdateStatus {
    pub(super) fn is_available(&self) -> bool {
        matches!(self, UpdateStatus::Available)
    }

    /// Whether a check or install is running, so a second action must be ignored.
    pub(super) fn is_busy(&self) -> bool {
        matches!(self, UpdateStatus::Checking | UpdateStatus::Downloading)
    }
}

/// Blocking: the newest release's version and notes when it is strictly newer than the running
/// build, or `None` when this build is current. Runs on the tokio blocking pool via
/// `Runtime::spawn_blocking`.
fn check_latest(language: LanguageSetting) -> Result<Option<(String, Option<String>)>, String> {
    let updater = self_update::backends::manifest::Update::configure()
        .manifest_url(MANIFEST)
        .bin_name(BIN_NAME)
        .target(PLATFORM)
        .current_version(APP_VERSION)
        .timeout(UPDATE_TIMEOUT)
        .build()
        .map_err(|error| error.to_string())?;
    let releases = updater
        .get_latest_release()
        .map_err(|error| error.to_string())?;
    if !releases
        .is_update_available()
        .map_err(|error| error.to_string())?
    {
        return Ok(None);
    }
    let Some(release) = releases.latest() else {
        return Ok(None);
    };
    let version = release.version().to_string();
    // Read now, so 关于 can show what installing would bring without a second check.
    let notes = changelog::version_notes(&version, language, fetch_release_file);
    Ok(Some((version, notes)))
}

/// Blocking: a changelog file published with the newest release. Only the English one is.
fn fetch_release_file(file: &str) -> Option<String> {
    (file == changelog::ENGLISH_CHANGELOG)
        .then(|| fetch_text(RELEASE_NOTES))
        .flatten()
}

/// A plain text file over HTTPS, with the User-Agent GitHub requires.
fn fetch_text(url: &str) -> Option<String> {
    use self_update::http_client::{HttpClient, UreqClient, header};
    let mut headers = self_update::http_client::HeaderMap::new();
    headers.insert(
        header::USER_AGENT,
        format!("{BIN_NAME}/{APP_VERSION}").parse().ok()?,
    );
    let client = UreqClient::default();
    let response = client
        .get(url, &headers, Some(Duration::from_secs(20)))
        .ok()?;
    let mut text = String::new();
    response.body().read_to_string(&mut text).ok()?;
    Some(text)
}

type Progress = tokio::sync::mpsc::UnboundedSender<(u64, Option<u64>)>;

/// Blocking: download and install the newest release, returning the installed version. The caller
/// relaunches the process afterwards.
///
/// Every chunk the transport reads is forwarded over `progress` as
/// `(bytes_downloaded_so_far, total_bytes)` so the UI can show a live progress bar; `total_bytes`
/// is `None` when the server sends no `Content-Length` (the bar then runs indeterminate). The
/// callback is `Fn` and the sender is `Send + Sync`, so it can be moved into `self_update`.
fn install_latest(progress: Progress) -> Result<String, String> {
    // A macOS bundle carries its servers and is replaced as a whole.
    #[cfg(not(target_os = "macos"))]
    if let Some(dir) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(std::path::Path::parent)
    {
        install_servers(dir, MANIFEST, APP_VERSION, &progress)?;
    }
    let mut builder = update_builder(MANIFEST, APP_VERSION, progress);
    builder.bin_name(BIN_NAME).target(PLATFORM);
    // Only the install path cares about the archive's shape: detection just matches the asset name.
    #[cfg(target_os = "macos")]
    configure_macos_layout(&mut builder);

    let updater = builder.build().map_err(|error| error.to_string())?;
    let status = updater.update().map_err(|error| error.to_string())?;
    Ok(status.version().to_string())
}

/// Replace the `rustgrid-server-linux-*` files kept in `dir` with the newest release's: a remote
/// connection needs the server and the app to be the same version. Files that are not there are not
/// added. This runs before the app is replaced, so a failure leaves the update to be retried.
#[cfg(not(target_os = "macos"))]
fn install_servers(
    dir: &std::path::Path,
    manifest: &str,
    current: &str,
    progress: &Progress,
) -> Result<(), String> {
    for name in SERVER_NAMES {
        let path = dir.join(name);
        if !path.is_file() {
            continue;
        }
        let mut builder = update_builder(manifest, current, progress.clone());
        builder
            .bin_name(name)
            .target(name)
            .bin_install_path(&path)
            // The download is "extracted" into its own folder: under the asset's name it would be
            // copied onto itself and end up empty.
            .bin_path_in_archive("server");
        builder
            .build()
            .and_then(|updater| updater.update())
            .map_err(|error| format!("{name}: {error}"))?;
    }
    Ok(())
}

/// The options every download of an update shares.
fn update_builder(
    manifest: &str,
    current: &str,
    progress: Progress,
) -> self_update::backends::manifest::UpdateBuilder {
    let mut builder = self_update::backends::manifest::Update::configure();
    builder
        .manifest_url(manifest)
        .current_version(current)
        // The manifest carries a sha256 per asset: a truncated download fails here instead of being
        // installed.
        .verify_release_digest(true)
        // Non-interactive: never print to stdio or block on stdin (this is a GUI process).
        .no_confirm(true)
        .show_output(false)
        .show_download_progress(false)
        .progress_callback(move |downloaded, total| {
            // A closed receiver (the About window / app is gone) just drops the sample.
            let _ = progress.send((downloaded, total));
        });
    builder
}

/// Human-readable byte count for the download progress caption (e.g. `12.3 MB`).
pub(super) fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// The download progress as a 0–100 percentage, when the server sent a positive `Content-Length`.
pub(super) fn progress_percent(downloaded: u64, total: Option<u64>) -> Option<u32> {
    match total {
        Some(total) if total > 0 => {
            Some(((downloaded.min(total) as f64 / total as f64) * 100.0).round() as u32)
        }
        _ => None,
    }
}

/// Start the freshly replaced executable. The child is marked with `RUSTGRID_RESTARTED`, which
/// makes the single-instance guard wait (see `single_instance`) for this process to exit and release
/// its lock before it decides another copy is running.
fn spawn_relaunched_process() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .env("RUSTGRID_RESTARTED", "1")
            .spawn();
    }
}

impl AppView {
    /// Start a background update check. Deliberately does not notify: the startup call runs during
    /// `render` (where a frame is already in progress) and the completion callback notifies.
    ///
    /// `manual` (the 关于 button) reports failures in the UI; the quiet startup check swallows them
    /// (a missing network or a repository with no releases yet must not raise a red flag on launch).
    pub(super) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<'_, Self>) {
        if self.update_status.is_busy() || matches!(self.update_status, UpdateStatus::Installed) {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        let runtime = self.runtime.clone();
        let language = self.language;
        cx.spawn(async move |this, cx| {
            let result = runtime.spawn_blocking(move || check_latest(language)).await;
            let _ = this.update(cx, move |app, cx| {
                match result {
                    Ok(Ok(Some((version, notes)))) => {
                        app.update_version = Some(version);
                        app.update_notes = notes;
                        app.update_status = UpdateStatus::Available;
                    }
                    Ok(Ok(None)) => {
                        app.update_version = None;
                        app.update_notes = None;
                        app.update_status = UpdateStatus::UpToDate;
                    }
                    Ok(Err(error)) => {
                        app.fail_update_check(manual, error);
                    }
                    Err(error) => {
                        app.fail_update_check(manual, error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-read an available release's notes in the UI's new language after a language change.
    ///
    /// The notes are fetched in the language they are shown in (see [`changelog::version_notes`]),
    /// so keeping the previous language's text would leave 选项 → 关于 half-translated. Nothing
    /// happens without an available release, and a failed refetch keeps the old notes rather than
    /// blanking a panel that was already showing something.
    pub(super) fn refresh_update_notes(&mut self, cx: &mut Context<'_, Self>) {
        let Some(version) = self.update_version.clone() else {
            return;
        };
        let language = self.language;
        let runtime = self.runtime.clone();
        let fetch_version = version.clone();
        cx.spawn(async move |this, cx| {
            let fetched = runtime
                .spawn_blocking(move || {
                    changelog::version_notes(&fetch_version, language, fetch_release_file)
                })
                .await;
            let _ = this.update(cx, move |app, cx| {
                if app.language != language
                    || app.update_version.as_deref() != Some(version.as_str())
                {
                    return;
                }
                if let Ok(Some(notes)) = fetched {
                    app.update_notes = Some(notes);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Record a failed check: a manual check keeps the error for 关于; a quiet startup check resets
    /// to idle instead.
    fn fail_update_check(&mut self, manual: bool, error: String) {
        self.update_status = if manual {
            UpdateStatus::Failed(error)
        } else {
            UpdateStatus::Idle
        };
    }

    /// Download and install the newest release, then relaunch into it. Ignored while busy.
    ///
    /// The blocking install reports each read chunk over an unbounded channel; a second task
    /// drains it into `update_progress` so the titlebar and the 关于 page reflect the download
    /// live. The channel closes when the install finishes, which also ends the drain task.
    pub(super) fn install_update(&mut self, cx: &mut Context<'_, Self>) {
        if self.update_status.is_busy() || matches!(self.update_status, UpdateStatus::Installed) {
            return;
        }
        self.update_status = UpdateStatus::Downloading;
        self.update_progress = None;
        cx.notify();
        let runtime = self.runtime.clone();
        let (progress_tx, mut progress_rx) =
            tokio::sync::mpsc::unbounded_channel::<(u64, Option<u64>)>();

        // Drain download progress into the UI while the install runs on the blocking pool.
        cx.spawn(async move |this, cx| {
            while let Some((downloaded, total)) = progress_rx.recv().await {
                let _ = this.update(cx, |app, cx| {
                    app.update_progress = Some((downloaded, total));
                    cx.notify();
                });
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn_blocking(move || install_latest(progress_tx))
                .await;
            match result {
                Ok(Ok(version)) => {
                    let _ = this.update(cx, move |app, cx| {
                        app.update_version = Some(version);
                        app.update_status = UpdateStatus::Installed;
                        app.update_progress = None;
                        cx.notify();
                        // The on-disk executable has been replaced; hand over to it.
                        app.relaunch(cx);
                    });
                }
                Ok(Err(error)) => {
                    let _ = this.update(cx, move |app, cx| {
                        app.update_status = UpdateStatus::Failed(error);
                        app.update_progress = None;
                        cx.notify();
                    });
                }
                Err(error) => {
                    let message = error.to_string();
                    let _ = this.update(cx, move |app, cx| {
                        app.update_status = UpdateStatus::Failed(message);
                        app.update_progress = None;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// Relaunch the freshly replaced executable and exit this process.
    ///
    /// On Windows the exit must go through GPUI rather than `std::process::exit`: `exit` runs the
    /// CRT/thread-local teardown before `ExitProcess` destroys the remaining HWNDs, so the window
    /// procedure runs during process shutdown and reads a GPUI thread-local that was already
    /// destroyed — a panic that surfaces as the "RustGrid has stopped working" crash dialog
    /// (issue #143). Closing every window through GPUI and quitting the event loop lets the
    /// platform destroy the windows (and return from `main`) while the app state is still alive.
    fn relaunch(&mut self, cx: &mut Context<'_, Self>) {
        #[cfg(target_os = "windows")]
        {
            let main_id = self.main_window_id;
            // Deferred because the caller is inside an `AppView` update and closing a window runs
            // the window-closed observers, which update `AppView` again.
            cx.defer(move |cx| {
                let mut windows = cx.windows();
                // Close the main window last: its close observer asks the app to quit, and every
                // window's `DestroyWindow` task has to be queued before the message loop ends.
                if let Some(index) = windows
                    .iter()
                    .position(|handle| Some(handle.window_id()) == main_id)
                {
                    let main = windows.remove(index);
                    windows.push(main);
                }
                for handle in windows {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                spawn_relaunched_process();
                cx.quit();
            });
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = cx;
            spawn_relaunched_process();
            std::process::exit(0);
        }
    }

    /// The human-readable status shown in 选项 → 关于.
    fn update_status_text(&self) -> String {
        match &self.update_status {
            UpdateStatus::Idle => String::new(),
            UpdateStatus::Checking => t!("about.checking").to_string(),
            UpdateStatus::UpToDate => t!("about.up_to_date").to_string(),
            UpdateStatus::Available => t!(
                "about.available",
                version = self.update_version.clone().unwrap_or_default()
            )
            .to_string(),
            UpdateStatus::Downloading => t!("about.downloading").to_string(),
            UpdateStatus::Installed => t!("about.installed").to_string(),
            UpdateStatus::Failed(error) => t!("about.failed", error = error.clone()).to_string(),
        }
    }

    /// The titlebar's update affordance, shown only when a check found a newer release (or an
    /// install is running / just finished). Returns an empty element when there is nothing to show.
    pub(super) fn titlebar_update_button(
        &self,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        // `label` is `None` for the available state: the update affordance is just a compact
        // download icon, with the version available on hover.
        let (icon, label, color) = match &self.update_status {
            UpdateStatus::Available => ("icons/update.svg", None, theme.brand),
            UpdateStatus::Downloading => {
                let label = match self
                    .update_progress
                    .and_then(|(downloaded, total)| progress_percent(downloaded, total))
                {
                    Some(percent) => {
                        t!("update.downloading_percent", percent = percent).to_string()
                    }
                    None => t!("update.downloading").to_string(),
                };
                ("icons/refresh.svg", Some(label), theme.text_muted)
            }
            UpdateStatus::Installed => (
                "icons/check.svg",
                Some(t!("update.restarting").to_string()),
                theme.brand,
            ),
            UpdateStatus::Failed(_) => (
                "icons/warning_mark.svg",
                Some(t!("update.retry").to_string()),
                theme.danger,
            ),
            UpdateStatus::Idle | UpdateStatus::Checking | UpdateStatus::UpToDate => {
                return div().into_any_element();
            }
        };
        let busy = matches!(
            self.update_status,
            UpdateStatus::Downloading | UpdateStatus::Installed
        );
        let tooltip = match &self.update_version {
            Some(version) => t!("about.available", version = version.clone()).to_string(),
            None => t!("update.button").to_string(),
        };
        let mut button = div()
            .id("titlebar-update")
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap_1()
            .h(px(26.0))
            .rounded_full()
            .when(label.is_some(), |style| style.px_2())
            .when(label.is_none(), |style| style.w(px(26.0)))
            .text_size(px(12.0))
            .text_color(rgb(color))
            .when(!busy, move |style| {
                style
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
            })
            .on_click(cx.listener(|this, _event, _window, cx| {
                if this.update_status.is_available() {
                    this.install_update(cx);
                } else if matches!(this.update_status, UpdateStatus::Failed(_)) {
                    this.check_for_updates(true, cx);
                    cx.notify();
                }
            }))
            .child(
                svg()
                    .path(icon)
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_none()
                    .text_color(rgb(color)),
            );
        if let Some(label) = label {
            button = button.child(label);
        }
        button.tooltip(ui::text_tooltip(tooltip)).into_any_element()
    }

    /// The 关于 page: app identity, current version, the manual update controls and the changelog.
    pub(super) fn options_about_body(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let status_color = if matches!(self.update_status, UpdateStatus::Failed(_)) {
            theme.danger
        } else {
            theme.text_muted
        };

        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .flex_none()
            .child(self.dialog_button(
                "about-check",
                t!("about.check").to_string(),
                false,
                cx.listener(|this, _event, _window, cx| {
                    this.check_for_updates(true, cx);
                    cx.notify();
                }),
            ));
        if self.update_status.is_available() {
            actions = actions.child(self.dialog_button(
                "about-install",
                t!("about.install").to_string(),
                true,
                cx.listener(|this, _event, _window, cx| this.install_update(cx)),
            ));
        }

        // The status doubles as the row's description: error text wraps here instead of pushing the
        // buttons out, and a running download's progress bar sits under it.
        let mut status = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(status_color))
                    .child(self.update_status_text()),
            );
        if let Some(progress) = self.download_progress_element(theme) {
            status = status.child(div().w_full().max_w(px(360.0)).child(progress));
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            // Identity: the logo beside the name, version and one-line description, so the page does
            // not open with a tall centred column and two empty halves.
            .child(
                settings_card(theme)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_4()
                            .w_full()
                            .px(px(20.0))
                            .py(px(18.0))
                            .child(
                                img(ImageSource::Resource(Resource::Embedded("logo.png".into())))
                                    .w(px(48.0))
                                    .h(px(48.0))
                                    .rounded(px(12.0))
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(17.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .child(t!("app.title").to_string()),
                                            )
                                            .child(
                                                div()
                                                    .px(px(7.0))
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(rgb(theme.header_bg))
                                                    .text_size(px(11.0))
                                                    .text_color(rgb(theme.text_muted))
                                                    .child(
                                                        t!("about.version", version = APP_VERSION)
                                                            .to_string(),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(rgb(theme.text_muted))
                                            .child(t!("about.description").to_string()),
                                    ),
                            ),
                    )
                    .child(self.about_github_link(theme)),
            )
            .child(section_label(theme, t!("about.update").to_string()))
            .child(
                settings_card(theme).child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .w_full()
                        .px(px(14.0))
                        .py(px(11.0))
                        .child(status)
                        .child(actions),
                ),
            )
            // The newer release's changelog — and only while there is one to describe (see
            // `changelog_panel`).
            .when_some(self.changelog_panel(theme), |element, panel| {
                element.child(panel)
            })
    }

    /// The GitHub link row at the bottom of 关于's identity card: icon, label, repository address
    /// and a chevron, so it reads as an openable link instead of an unlabelled icon. Clicking it
    /// opens the project's repository in the browser.
    fn about_github_link(&self, theme: Theme) -> impl IntoElement {
        div()
            .id("about-github")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .w_full()
            .px(px(20.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(rgb(theme.border))
            .cursor_pointer()
            .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
            .on_click(|_event, _window, _cx| open_in_browser(GITHUB_URL))
            .child(
                svg()
                    .path("icons/github.svg")
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme.text))
                    .child(t!("about.github").to_string()),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(GITHUB_URL.trim_start_matches("https://")),
            )
            .child(div().flex_1())
            .child(
                svg()
                    .path("icons/chevron-right.svg")
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
    }

    /// The changelog at the foot of 关于: what installing the newer release would bring, in the UI's
    /// own language (so a 简体中文界面 shows the Chinese changelog).
    ///
    /// `None` — the section stays off the page — when there is nothing to describe: this build is
    /// the newest release, or the newer release documents itself in neither place (see
    /// [`changelog`]). It never falls back to this build's own entry, which would label the running
    /// version as the update.
    fn changelog_panel(&self, theme: Theme) -> Option<AnyElement> {
        let notes = changelog::notes(self.update_notes.as_deref());
        if notes.is_empty() {
            return None;
        }
        let mut lines = div().flex().flex_col().gap_2().w_full();
        // The button's copy text is the whole section; a drag can still select only what it covers.
        let full_text = notes
            .iter()
            .map(|note| match note {
                changelog::NoteLine::Version { version, date } => match date {
                    Some(date) => format!("{version}  {date}"),
                    None => version.clone(),
                },
                changelog::NoteLine::Group(group) => group.clone(),
                changelog::NoteLine::Bullet(item) => format!("• {item}"),
                changelog::NoteLine::Text(text) => text.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        for (order, note) in notes.into_iter().enumerate() {
            let order = order as u64;
            // Each line is its own selection participant with a document order, so a drag can
            // cross lines and Ctrl+C copies the whole selected range in reading order.
            let (text, size, weight, color, spaced) = match note {
                changelog::NoteLine::Version { version, date } => (
                    match date {
                        Some(date) => format!("{version}  {date}"),
                        None => version,
                    },
                    13.0,
                    FontWeight::SEMIBOLD,
                    theme.text,
                    false,
                ),
                changelog::NoteLine::Group(group) => {
                    (group, 12.0, FontWeight::MEDIUM, theme.brand, true)
                }
                changelog::NoteLine::Bullet(item) => (
                    format!("• {item}"),
                    12.0,
                    FontWeight::NORMAL,
                    theme.text,
                    false,
                ),
                changelog::NoteLine::Text(text) => {
                    (text, 12.0, FontWeight::NORMAL, theme.text, false)
                }
            };
            let mut line = div()
                .w_full()
                .text_size(px(size))
                .font_weight(weight)
                .text_color(rgb(color))
                .cursor_text();
            if spaced {
                line = line.mt_1();
            }
            lines = lines.child(
                line.child(
                    SelectableText::new(("about-changelog-line", order), text)
                        .document_order(order)
                        .selection_color(rgba((theme.grid_selection_bg << 8) | 0x59).into()),
                ),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .child(section_label(theme, t!("about.changelog").to_string()))
                        .child(ui::popup_button(
                            "about-changelog-copy",
                            t!("about.copy_changelog").to_string(),
                            false,
                            theme,
                            move |_event, _window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(full_text.clone()));
                            },
                        )),
                )
                .child(
                    div()
                        .id("about-changelog")
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_h(px(280.0))
                        .p_3()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(rgb(theme.border))
                        .bg(rgb(theme.dialog_face))
                        .overflow_y_scroll()
                        .child(lines),
                )
                .into_any_element(),
        )
    }

    /// The live download progress bar and byte caption for the 关于 page. `None` unless an install
    /// is running; the bar is indeterminate until the server's `Content-Length` gives a percentage.
    fn download_progress_element(&self, theme: Theme) -> Option<AnyElement> {
        if !matches!(self.update_status, UpdateStatus::Downloading) {
            return None;
        }
        let (downloaded, total) = self.update_progress.unwrap_or((0, None));
        let percent = progress_percent(downloaded, total);
        let caption = match (total, percent) {
            (Some(total), Some(percent)) if total > 0 => t!(
                "about.progress",
                percent = percent,
                done = format_bytes(downloaded),
                total = format_bytes(total)
            )
            .to_string(),
            _ => t!("about.progress_unknown", done = format_bytes(downloaded)).to_string(),
        };
        let bar = gpui_kit::component::progress::Progress::new("about-update-progress")
            .with_size(gpui_kit::component::Size::XSmall)
            .color(rgb(theme.brand))
            .value(percent.map(|percent| percent as f32).unwrap_or(0.0))
            // No total yet: run the indeterminate sliding animation (the byte caption still
            // advances), so the UI never looks frozen while the archive streams in.
            .loading(percent.is_none());
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .child(bar)
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.text_muted))
                        .child(caption),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_only_come_from_the_fork() {
        for url in [MANIFEST, RELEASE_NOTES] {
            assert!(url.starts_with(&format!("{GITHUB_URL}/releases/latest/download/")));
        }
        assert!(GITHUB_URL.ends_with("/CamiloGato/rustgrid"));
    }

    /// `release.yml` numbers the builds of one version: each must be offered to the one before it,
    /// and so must the first build of the next version.
    #[test]
    fn every_published_build_is_newer_than_the_previous_one() {
        let versions = [
            "0.1.33-fork.9",
            "0.1.33-fork.10",
            "0.1.34-fork.11",
            "0.2.0-fork.12",
        ];
        for pair in versions.windows(2) {
            assert!(self_update::version::bump_is_greater(pair[0], pair[1]).unwrap());
        }
    }

    /// Serves fixed files over HTTP on this machine until the test ends.
    #[cfg(not(target_os = "macos"))]
    fn serve(files: Vec<(String, Vec<u8>)>, listener: std::net::TcpListener) {
        use std::io::{BufRead as _, Write as _};
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = String::new();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let path = request.split(' ').nth(1).unwrap_or_default();
                let body = files.iter().find(|(name, _)| name == path);
                let status = if body.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let body = body.map(|(_, body)| body.as_slice()).unwrap_or_default();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_servers_beside_the_app_are_updated_with_it() {
        let dir = std::env::temp_dir().join(format!(
            "rustgrid-update-servers-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let [installed, absent] = SERVER_NAMES;
        std::fs::write(dir.join(installed), "old").unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let manifest = |digest: &str| {
            let assets = [installed, absent].map(|name| {
                format!(
                    r#"{{"name": "{name}", "url": "{base}/{name}", "digest": "sha256:{digest}"}}"#
                )
            });
            format!(
                r#"{{"schema": 1, "releases": [{{"version": "0.1.33-fork.2", "assets": [
                    {{"name": "RustGrid-0.1.33-fork.2-linux-x64.tar.gz", "url": "{base}/none"}}, {}]}}]}}"#,
                assets.join(",")
            )
            .into_bytes()
        };
        serve(
            vec![
                // sha256 of "hello"
                (
                    "/good.json".into(),
                    manifest("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"),
                ),
                ("/bad.json".into(), manifest(&"0".repeat(64))),
                (format!("/{installed}"), b"hello".to_vec()),
            ],
            listener,
        );
        let (progress, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let install = |file: &str, current: &str| {
            install_servers(&dir, &format!("{base}/{file}"), current, &progress)
        };
        let content = || std::fs::read_to_string(dir.join(installed)).unwrap();

        assert!(install("bad.json", "0.1.33-fork.1").is_err());
        assert_eq!(content(), "old", "a damaged download is not installed");
        install("good.json", "0.1.33-fork.1").unwrap();
        assert_eq!(content(), "hello");
        assert!(!dir.join(absent).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "network: reads the live release"]
    fn the_live_release_is_readable() {
        if let Some((version, notes)) = check_latest(LanguageSetting::En).unwrap() {
            assert_ne!(version, APP_VERSION);
            assert!(notes.unwrap().starts_with(&format!("## [{version}]")));
        }
    }
}
