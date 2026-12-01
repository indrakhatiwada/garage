//! Background-removal workflow: preview the selected cutout and export all
//! listed images as transparent PNG copies. Every byte is written by the
//! local engine; this module only builds requests and renders results.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

use super::*;
use crate::engine::Features;
use crate::jobs::{Job, Tool};
use crate::views::output_folders;

/// Garage ships as an extracted folder, not an installer: never advise a
/// reinstall. Name the missing piece and point at a complete build instead.
fn unavailable_message(features: &Features) -> String {
    let mut message = if !features.background_model {
        "The segmentation model file is missing from the engine bundle.".to_string()
    } else if !features.background_runtime {
        "This build could not load the ONNX runtime needed for background removal.".to_string()
    } else {
        "Background removal is unavailable in this build.".to_string()
    };
    let (package, script) = if cfg!(target_os = "windows") {
        ("Garage.exe together with the garage-engine folder", "scripts/build-windows.ps1")
    } else {
        ("the garage binary together with the garage-engine folder", "scripts/build-linux.sh")
    };
    message.push_str(&format!(
        " Use a complete release package containing {package}, or rebuild with {script}."
    ));
    if features.background_runtime && !features.background_model {
        message.push_str(" You can also download the model below.");
    }
    let detail = features.background_detail.trim();
    if !detail.is_empty() && detail != "ok" {
        message.push_str(&format!(" Engine detail: {detail}"));
    }
    message
}

impl ImagesView {
    pub(super) fn ensure_background(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.files.get(self.selected).cloned() else {
            self.bg_preview = None;
            self.bg_source = None;
            return;
        };
        if self.bg_source.as_ref() == Some(&path) {
            return;
        }
        if let Some(id) = self.bg_preview_job.take() {
            self.engine.cancel(&id);
        }
        self.bg_source = Some(path.clone());
        self.bg_preview = None;
        self.bg_preview_dims = None;
        self.bg_revision += 1;
        let dst = self
            .cache_dir
            .join(format!("background-{}-{}.png", self.bg_revision, std::process::id()));
        let id = self.engine.call(
            "image.background_preview",
            json!({"src": path.to_string_lossy(), "dst": dst.to_string_lossy()}),
        );
        self.jobs.update(cx, |jobs, cx| {
            jobs.start(id.clone(), Tool::Images, "Removing background…");
            cx.notify();
        });
        self.bg_preview_job = Some(id);
        cx.notify();
    }

    pub(super) fn run_background(&mut self, cx: &mut Context<Self>) {
        if self.files.is_empty() || !self.engine.features().background {
            return;
        }
        let args = json!({
            "paths": self.files.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
            "out_dir": self.output_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
        });
        let id = self.engine.call("image.background", args);
        self.jobs.update(cx, |jobs, _| {
            jobs.start_export(id.clone(), Tool::Images, "queued");
        });
        self.bg_job = Some(id);
        cx.notify();
    }

    /// Opt-in fallback for packages that shipped without the model. The Rust
    /// side owns the download and checksum; the engine just finds the file on
    /// the next ping through `GARAGE_MODEL_DIR`.
    pub(super) fn start_model_download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model_download.as_ref().is_some_and(|state| state.busy) {
            return;
        }
        self.model_download = Some(ModelDownload {
            busy: true,
            pct: 0.0,
            note: "Preparing…".into(),
            error: None,
        });
        let (tx, rx) = async_channel::unbounded::<ModelDownloadEvent>();
        self._model_download_task = Some(cx.spawn_in(window, async move |this, cx| {
            let writer = tx.clone();
            let error_writer = tx.clone();
            match std::thread::Builder::new()
                .name("garage-model-download".into())
                .spawn(move || {
                    let result = crate::model::download(|pct, note| {
                        let _ = writer.send_blocking(ModelDownloadEvent::Progress(
                            pct,
                            note.to_string(),
                        ));
                    });
                    let _ = writer.send_blocking(ModelDownloadEvent::Done(result));
                }) {
                Ok(_handle) => {} // detached; events arrive on the channel
                Err(error) => {
                    let _ = error_writer.send_blocking(ModelDownloadEvent::Done(Err(format!(
                        "Could not start the download: {error}"
                    ))));
                }
            }
            while let Ok(event) = rx.recv().await {
                let finished = matches!(event, ModelDownloadEvent::Done(_));
                let alive = this.update(cx, |view, cx| {
                    match event {
                        ModelDownloadEvent::Progress(pct, note) => {
                            if let Some(state) = view.model_download.as_mut() {
                                state.pct = pct;
                                state.note = note;
                            }
                        }
                        ModelDownloadEvent::Done(Ok(_path)) => {
                            view.model_download = None;
                            view.engine.refresh_features();
                            // The earlier preview failed before the model existed.
                            view.bg_source = None;
                            view.ensure_background(cx);
                        }
                        ModelDownloadEvent::Done(Err(error)) => {
                            view.model_download = Some(ModelDownload {
                                busy: false,
                                pct: 0.0,
                                note: String::new(),
                                error: Some(error),
                            });
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() || finished {
                    break;
                }
            }
        }));
        cx.notify();
    }

    pub(super) fn background_settings(&self, cx: &mut Context<Self>) -> Div {
        let features = self.engine.features();
        let available = features.background;
        let job: Option<Job> = self.jobs.read(cx).get(&self.bg_job).cloned();
        let busy = job.as_ref().map(Job::is_running).unwrap_or(false);
        let model_state = self.model_download.clone();
        let model_busy = model_state.as_ref().is_some_and(|state| state.busy);
        let model_error = model_state.as_ref().and_then(|state| state.error.clone());
        let model_progress = model_state.as_ref().filter(|state| state.busy).map(|state| {
            format!("Downloading model… {:.0}% — {}", state.pct, state.note)
        });
        let download_label = if model_busy {
            "Downloading…"
        } else if model_state.is_some() {
            "Retry download"
        } else {
            "Download model (~171 MiB)"
        };
        let output_note = self
            .output_dir
            .as_ref()
            .map(|path| format!("Saving to {}", path.display()))
            .unwrap_or_else(|| {
                "Saves transparent PNG copies beside the originals. Choose an output folder to change this."
                    .to_string()
            });
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(field_label("Background removal", cx))
            .child(note(
                "A local segmentation model finds the subject in each image. Exports are transparent PNG copies; originals are never changed.",
                cx,
            ))
            .child(note(output_note, cx))
            .when(!available && !features.background_runtime, |el| {
                el.child(error_box(&unavailable_message(&features), cx))
            })
            .when(!available && features.background_runtime, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(error_box(&unavailable_message(&features), cx))
                        .child(note(
                            format!(
                                "Downloading needs internet: {} (about 171 MiB). The file is saved to {} and verified with SHA-256. Nothing is uploaded.",
                                crate::model::MODEL_URL,
                                crate::model::model_path().display()
                            ),
                            cx,
                        ))
                        .when(model_progress.is_some(), |el| {
                            el.child(note(model_progress.clone().unwrap(), cx))
                        })
                        .when(model_error.is_some(), |el| {
                            el.child(error_box(model_error.as_deref().unwrap(), cx))
                        })
                        .child(
                            div().flex().justify_end().pt_1().child(
                                Button::new("images-model-download")
                                    .label(download_label)
                                    .primary()
                                    .h(px(38.))
                                    .disabled(model_busy)
                                    .tooltip(crate::model::MODEL_URL)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.start_model_download(window, cx)
                                    })),
                            ),
                        ),
                )
            })
            .child(
                div().flex().justify_end().pt_1().child(
                    Button::new("images-background-run")
                        .label(if busy {
                            "Removing…"
                        } else {
                            "Remove backgrounds"
                        })
                        .primary()
                        .h(px(38.))
                        .disabled(busy || self.files.is_empty() || !available)
                        .tooltip(if !available {
                            "Unavailable in this build"
                        } else if self.files.is_empty() {
                            "Add at least one image"
                        } else {
                            "Save transparent PNG copies"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.run_background(cx))),
                ),
            )
            .child(job_progress(job.as_ref(), cx));

        if let Some(result) = job.as_ref().and_then(Job::result) {
            let files = result.get("files").and_then(Value::as_array);
            let failed = result.get("failed").and_then(Value::as_u64).unwrap_or(0);
            let count = result.get("count").and_then(Value::as_u64).unwrap_or(0);
            body = body.child(
                result_section(cx)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_8()
                            .child(stat("Processed", count.to_string(), cx))
                            .child(stat("Failed", failed.to_string(), cx)),
                    )
                    .child(div().flex().flex_col().gap_1().children(
                        files.into_iter().flatten().map(|file| {
                            let dst = file
                                .get("dst")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let name = PathBuf::from(&dst)
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| dst.clone());
                            let detail = if let Some(error) = file.get("error").and_then(Value::as_str) {
                                error.to_string()
                            } else {
                                human_bytes(file.get("bytes").and_then(Value::as_u64).unwrap_or(0))
                            };
                            file_row(&name, detail, cx)
                        }),
                    )),
            );
            body = body.child(if failed > 0 && failed >= count {
                error_box("No images could be processed. See the failures above.", cx)
            } else {
                success_box("Done. Originals were not modified.", cx)
            });
            let folders = output_folders(result);
            let multiple = folders.len() > 1;
            for (index, dir) in folders.into_iter().enumerate() {
                let label = if multiple {
                    format!(
                        "Show in {}",
                        dir.file_name().unwrap_or_default().to_string_lossy()
                    )
                } else {
                    "Show in folder".into()
                };
                body = body.child(
                    Button::new(SharedString::from(format!("background-reveal-{index}")))
                        .small()
                        .ghost()
                        .label(label)
                        .tooltip(dir.to_string_lossy().to_string())
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&dir))),
                );
            }
        }
        body
    }
}
