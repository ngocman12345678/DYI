use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::core::platform;
use crate::{DyiLabWindow, FfmpegState};

use super::module::{
    format_rec_time, ConvertPreset, FfmpegCommand, FfmpegController, FfmpegSnapshot, RecordFormat,
};

pub struct FfmpegBridge {
    ctrl: Rc<FfmpegController>,
    last_rev: Cell<u64>,
    last_snap: RefCell<Option<FfmpegSnapshot>>,
}

impl FfmpegBridge {
    pub fn init(ui: &DyiLabWindow) -> Self {
        let ctrl = Rc::new(FfmpegController::start());
        let s = ui.global::<FfmpegState>();

        {
            let c = ctrl.clone();
            s.on_install_tools(move || c.send(FfmpegCommand::InstallTools));
        }
        {
            let c = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_set_format(move |idx| {
                let fmt = RecordFormat::from_index(idx);
                c.send(FfmpegCommand::SetRecordFormat(fmt));
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<FfmpegState>().set_rec_format(fmt.index());
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_toggle_record(move || c.send(FfmpegCommand::ToggleRecord));
        }
        {
            let c = ctrl.clone();
            s.on_toggle_region_record(move || c.send(FfmpegCommand::ToggleRegionRecord));
        }
        {
            let c = ctrl.clone();
            s.on_convert(move |preset_idx| {
                if let Some(path) = platform::pick_any_file_dialog() {
                    c.send(FfmpegCommand::ConvertFile {
                        path,
                        preset: ConvertPreset::from_index(preset_idx),
                    });
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_open_output(move || {
                let last = c.snapshot().last_output_path;
                if !last.is_empty() && std::path::Path::new(&last).exists() {
                    platform::open_file_location_native(&last);
                } else {
                    let dir = FfmpegController::recordings_dir();
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
            });
        }

        Self {
            ctrl,
            last_rev: Cell::new(0),
            last_snap: RefCell::new(None),
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow) {
        let rev = self.ctrl.revision();
        if rev == self.last_rev.get() {
            return;
        }
        self.last_rev.set(rev);
        let snap = self.ctrl.snapshot();
        if self.last_snap.borrow().as_ref() == Some(&snap) {
            return;
        }
        let st = ui.global::<FfmpegState>();
        st.set_tools_ok(snap.tools_installed);
        st.set_installing(snap.is_installing);
        st.set_recording(snap.is_recording);
        st.set_converting(snap.is_converting);
        st.set_rec_format(snap.record_format.index());
        st.set_rec_time(format_rec_time(snap.record_elapsed_sec).into());
        st.set_status(snap.status_text.clone().into());
        st.set_last_output(snap.last_output_path.clone().into());
        *self.last_snap.borrow_mut() = Some(snap);
    }

    pub fn toggle_region_record(&self) {
        self.ctrl.send(FfmpegCommand::ToggleRegionRecord);
    }

    pub fn stop(&self) {
        self.ctrl.stop();
    }
}
