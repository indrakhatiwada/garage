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
use crate::jobs::{Job, Tool};
use crate::views::output_folders;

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

    pub(super) fn background_settings(&self, cx: &mut Context<Self>) -> Div {
        let available = self.engine.features().background;
        let job: Option<Job> = self.jobs.read(cx).get(&self.bg_job).cloned();
        let busy = job.as_ref().map(Job::is_running).unwrap_or(false);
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
            .when(!available, |el| {
                el.child(error_box(
                    "The local segmentation model is not bundled with this engine. Reinstall Garage to enable background removal.",
                    cx,
                ))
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
                            "The local model is unavailable"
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
