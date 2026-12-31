// SPDX-License-Identifier: AGPL-3.0-or-later
//! Import a standalone copy without holding the window or the preview lane.
use super::*;
use crate::host::{project_epoch, spawn_long};
use std::sync::{Arc, Weak};

// The callback owns the guard. Even a refused job releases the slot when
// dropped. Other kinds of projects remain available throughout the import.
#[derive(Default)]
pub(super) struct Import(Weak<()>);

impl Import {
    fn begin(&mut self) -> Option<Arc<()>> {
        if self.0.upgrade().is_some() {
            return None;
        }
        let guard = Arc::new(());
        self.0 = Arc::downgrade(&guard);
        Some(guard)
    }

    pub(super) fn start(&mut self, folder: &Path, location: &str, studio: &mut Studio) {
        studio.notify(&t("mediaPane.importing"), false);
        let Some(guard) = self.begin() else {
            return;
        };
        let folder = folder.to_owned();
        let location = location.to_owned();
        let epoch = project_epoch();
        let revision = |s: &Studio| s.session.as_ref().map(|s| s.document().revision());
        let original = revision(studio);
        spawn_long(
            move || concat_host::kaipai::prepare(&folder)?.publish(&location, None),
            move |studio, _, _, result| {
                drop(guard);
                match result {
                    Err(error) => studio.notify(&error, true),
                    Ok(project)
                        if epoch != project_epoch()
                            || original != revision(studio)
                            || studio.echo.is_some() =>
                    {
                        studio.notify(
                            &format!("{} · {}", t("studio.projectSaved"), project.path),
                            false,
                        );
                    }
                    Ok(project) => match studio.open_project(project) {
                        Ok(()) => {
                            studio.notify("开拍工程已导入，兼容性详情见 kaipai-import.json", false)
                        }
                        Err(error) => studio.notify(&error, true),
                    },
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_import_rejects_a_second_job_and_releases_on_drop() {
        let mut import = Import::default();
        let guard = import.begin().unwrap();
        assert!(import.begin().is_none());
        drop(guard);
        assert!(import.begin().is_some());
    }
}
