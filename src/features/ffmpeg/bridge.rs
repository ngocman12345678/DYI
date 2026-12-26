use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::core::config::{save_dyi_config, DyiConfig};
use crate::core::platform;
use crate::{DyiLabWindow, FfmpegState};

use super::module::{
    format_rec_time, FfmpegCommand, FfmpegController, FfmpegSnapshot, OutputFormat, QuickPreset,
    RecordFormat, VideoCodec,
};

pub struct FfmpegBridge {
    ctrl: Rc<FfmpegController>,
    last_rev: Cell<u64>,
    last_snap: RefCell<Option<FfmpegSnapshot>>,
}

impl FfmpegBridge {
    pub fn init(ui: &DyiLabWindow, config: Rc<RefCell<DyiConfig>>) -> Self {
        let ctrl = Rc::new(FfmpegController::start());
        let s = ui.global::<FfmpegState>();
        let initial_fmt = RecordFormat::from_index(config.borrow().ffmpeg_format);
        ctrl.send(FfmpegCommand::SetRecordFormat(initial_fmt));
        s.set_rec_format(initial_fmt.index());

        {
            let c = ctrl.clone();
            s.on_install_tools(move || c.send(FfmpegCommand::InstallTools));
        }
        {
            let c = ctrl.clone();
            s.on_reinstall_tools(move || c.send(FfmpegCommand::ReinstallTools));
        }
        {
            let c = ctrl.clone();
            let ui_weak = ui.as_weak();
            let cfg = config.clone();
            s.on_set_format(move |idx| {
                let fmt = RecordFormat::from_index(idx);
                {
                    let mut cfg_mut = cfg.borrow_mut();
                    cfg_mut.ffmpeg_format = fmt.index();
                    save_dyi_config(&cfg_mut);
                }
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
            s.on_set_preset(move |idx| c.send(FfmpegCommand::SetPreset(QuickPreset::from_index(idx))));
        }
        {
            let c = ctrl.clone();
            s.on_set_output_format(move |idx| {
                c.send(FfmpegCommand::SetOutputFormat(OutputFormat::from_index(idx)))
            });
        }
        {
            let c = ctrl.clone();
            s.on_set_codec(move |idx| c.send(FfmpegCommand::SetCodec(VideoCodec::from_index(idx))));
        }
        {
            let c = ctrl.clone();
            s.on_toggle_nvenc(move || c.send(FfmpegCommand::ToggleNvenc));
        }
        {
            let c = ctrl.clone();
            s.on_pick_files(move || {
                let paths = platform::pick_media_files_dialog();
                if !paths.is_empty() {
                    c.send(FfmpegCommand::EnqueueFiles(paths));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_clear_queue(move || c.send(FfmpegCommand::ClearQueue));
        }
        {
            let c = ctrl.clone();
            s.on_start_queue(move || {
                if c.snapshot().queue_count == 0 {
                    let paths = platform::pick_media_files_dialog();
                    if !paths.is_empty() {
                        c.send(FfmpegCommand::EnqueueFiles(paths));
                        c.send(FfmpegCommand::StartQueue);
                    }
                } else {
                    c.send(FfmpegCommand::StartQueue);
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_cancel_conversion(move || c.send(FfmpegCommand::CancelConversion));
        }
        {
            let c = ctrl.clone();
            s.on_retry_failed(move || c.send(FfmpegCommand::RetryFailed));
        }
        {
            let c = ctrl.clone();
            s.on_retry_cpu(move || c.send(FfmpegCommand::RetryWithCpu));
        }
        {
            let c = ctrl.clone();
            s.on_dismiss_status(move || c.send(FfmpegCommand::DismissStatus));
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
        {
            let c = ctrl.clone();
            s.on_open_file(move || {
                let last = c.snapshot().last_output_path;
                if !last.is_empty() && std::path::Path::new(&last).exists() {
                    platform::open_file_default_native(&last);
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
        st.set_is_done(snap.is_done);
        st.set_is_error(snap.is_error);

        st.set_rec_format(snap.record_format.index());
        st.set_rec_time(format_rec_time(snap.record_elapsed_sec).into());

        st.set_preset(snap.preset.index());
        st.set_output_format(snap.output_format.index());
        st.set_codec(snap.codec.index());
        st.set_use_nvenc(snap.use_nvenc);

        st.set_queue_count(snap.queue_count as i32);
        st.set_queue_item0_name(snap.queue_item0_name.clone().into());
        st.set_queue_item0_meta(snap.queue_item0_meta.clone().into());
        st.set_queue_item1_name(snap.queue_item1_name.clone().into());
        st.set_queue_item1_meta(snap.queue_item1_meta.clone().into());
        st.set_queue_overflow(snap.queue_overflow_count as i32);

        st.set_active_file(snap.active_file_name.clone().into());
        st.set_active_index(snap.active_index as i32);
        st.set_active_total(snap.active_total as i32);
        st.set_target_label(snap.active_target_label.clone().into());
        st.set_progress(snap.progress);
        st.set_progress_pct(snap.progress_pct as i32);
        st.set_speed_text(snap.speed_text.clone().into());
        st.set_eta_text(snap.eta_text.clone().into());
        st.set_render_meta(snap.render_meta.clone().into());

        st.set_done_title(snap.done_title.clone().into());
        st.set_done_sub(snap.done_sub.clone().into());
        st.set_done_collapsed(snap.done_collapsed.clone().into());

        st.set_error_title(snap.error_title.clone().into());
        st.set_error_detail(snap.error_detail.clone().into());
        st.set_error_collapsed(snap.error_collapsed.clone().into());
        st.set_error_is_nvenc(snap.error_is_nvenc);

        st.set_status(snap.status_text.clone().into());
        st.set_last_output(snap.last_output_path.clone().into());
        *self.last_snap.borrow_mut() = Some(snap);
    }

    pub fn toggle_region_record(&self) {
        self.ctrl.send(FfmpegCommand::ToggleRegionRecord);
    }

    pub fn enqueue_dropped_paths(&self, paths: Vec<String>) {
        self.ctrl.send(FfmpegCommand::EnqueueFiles(paths));
    }

    pub fn stop(&self) {
        self.ctrl.stop();
    }
}
