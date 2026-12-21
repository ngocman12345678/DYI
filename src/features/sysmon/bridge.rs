use std::cell::Cell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::core::config::launch_task_manager;
use crate::core::platform;
use crate::{DyiLabWindow, SysmonState, WIN_DYI};

use super::module::SystemMonitor;

pub struct SysmonBridge {
    monitor: Rc<SystemMonitor>,
    last_rev: Cell<u64>,
    last_key: Cell<(i32, i32, i32, i32, i32, i32)>,
}

impl SysmonBridge {
    pub fn init(ui: &DyiLabWindow) -> Self {
        let monitor = Rc::new(SystemMonitor::start());
        let state = ui.global::<SysmonState>();
        state.on_open_task_manager(launch_task_manager);

        let bridge = Self {
            monitor,
            last_rev: Cell::new(0),
            last_key: Cell::new((-1, -1, -1, -1, -1, -1)),
        };
        bridge.sync(ui);
        bridge
    }

    pub fn sync(&self, ui: &DyiLabWindow) {
        let is_viewing = platform::is_window_visible_for(WIN_DYI) && ui.get_active_tab() == 0;
        self.monitor.set_active(is_viewing);
        if !is_viewing {
            return;
        }

        let rev = self.monitor.revision();
        if rev == self.last_rev.get() {
            return;
        }
        self.last_rev.set(rev);

        let snap = self.monitor.snapshot();
        let s = ui.global::<SysmonState>();
        let key = (
            snap.cpu_pct.round() as i32,
            snap.ram_pct.round() as i32,
            snap.gpu_pct.round() as i32,
            snap.disk_pct.round() as i32,
            (snap.ram_used_gb * 10.0).round() as i32,
            snap.disk_c_used_gb.round() as i32,
        );
        if key != self.last_key.get() {
            self.last_key.set(key);
            s.set_cpu_pct(snap.cpu_pct);
            s.set_ram_pct(snap.ram_pct);
            s.set_gpu_pct(snap.gpu_pct);
            s.set_disk_pct(snap.disk_pct);
            s.set_peak_pct(snap.peak_pct);

            s.set_cpu_text(format!("{}%", key.0).into());
            s.set_ram_text_pct(format!("{}%", key.1).into());
            s.set_ram_detail(format!("{:.1}/{:.0}G", snap.ram_used_gb, snap.ram_total_gb).into());
            s.set_gpu_text(format!("{}%", key.2).into());
            s.set_disk_text(format!("{}%", key.3).into());
            s.set_disk_c_detail(
                format!("C: {:.0}/{:.0}G", snap.disk_c_used_gb, snap.disk_c_total_gb).into(),
            );
        }

        s.set_cpu_spark_line(snap.cpu_spark_line.into());
        s.set_cpu_spark_fill(snap.cpu_spark_fill.into());
        s.set_ram_spark_line(snap.ram_spark_line.into());
        s.set_ram_spark_fill(snap.ram_spark_fill.into());
        s.set_gpu_spark_line(snap.gpu_spark_line.into());
        s.set_gpu_spark_fill(snap.gpu_spark_fill.into());
        s.set_disk_spark_line(snap.disk_spark_line.into());
        s.set_disk_spark_fill(snap.disk_spark_fill.into());
    }

    pub fn stop(&self) {
        self.monitor.stop();
    }
}
