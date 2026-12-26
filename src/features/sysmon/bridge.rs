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
    threads: usize,
}

fn format_mbs(v: f32) -> String {
    if v >= 10.0 {
        format!("{:.0}", v)
    } else if v >= 0.05 {
        format!("{:.1}", v)
    } else {
        "0".to_string()
    }
}

impl SysmonBridge {
    pub fn init(ui: &DyiLabWindow) -> Self {
        let monitor = Rc::new(SystemMonitor::start());
        let state = ui.global::<SysmonState>();
        state.on_open_task_manager(launch_task_manager);
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0);
        if threads > 0 {
            state.set_cpu_cores_text(format!("{}T", threads).into());
        }

        let bridge = Self {
            monitor,
            last_rev: Cell::new(0),
            threads,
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

        let cpu_i = snap.cpu_pct.round() as i32;
        let ram_i = snap.ram_pct.round() as i32;
        let gpu_i = snap.gpu_pct.round() as i32;
        let disk_i = snap.disk_pct.round() as i32;

        s.set_cpu_pct(snap.cpu_pct);
        s.set_ram_pct(snap.ram_pct);
        s.set_gpu_pct(snap.gpu_pct);
        s.set_disk_pct(snap.disk_pct);
        s.set_peak_pct(snap.peak_pct);

        s.set_cpu_text(format!("{cpu_i}%").into());
        s.set_ram_text_pct(format!("{ram_i}%").into());
        s.set_ram_detail(format!("{:.1}/{:.0}G", snap.ram_used_gb, snap.ram_total_gb).into());
        s.set_ram_used_text(format!("{:.1} GB", snap.ram_used_gb).into());
        s.set_ram_meta_text(format!("{ram_i}% · {:.0} GB", snap.ram_total_gb).into());
        let ram_free = (snap.ram_total_gb - snap.ram_used_gb).max(0.0);
        let ram_right = match snap.ram_speed_mts {
            Some(mts) => format!("{mts} MT/s"),
            None => format!("{:.1}G trống", ram_free),
        };
        s.set_ram_free_text(ram_right.into());

        s.set_gpu_text(format!("{gpu_i}%").into());
        s.set_disk_text(format!("{disk_i}%").into());
        s.set_disk_c_detail(
            format!(
                "R {} · W {} MB/s",
                format_mbs(snap.disk_read_mbs),
                format_mbs(snap.disk_write_mbs)
            )
            .into(),
        );
        let disk_free = (snap.disk_c_total_gb - snap.disk_c_used_gb).max(0.0);
        s.set_disk_free_text(format!("{} · {:.0}G trống", snap.disk_bus_tag, disk_free).into());

        // Power, Clock, Core & Temp telemetry (matches Z3j0fv / T5drYY)
        let p = &snap.power;
        let cpu_w = p.cpu_watts.round() as i32;
        let gpu_w = p.gpu_watts.round() as i32;
        let oth_w = p.other_watts.round() as i32;
        let tot_w = p.total_watts.round() as i32;
        let peak_w = snap.peak_total_watts.round() as i32;
        let measured_tot = p.total_measured || p.gpu_measured;

        s.set_cpu_watt_text(
            if p.cpu_measured {
                format!("{cpu_w}W")
            } else {
                format!("~{cpu_w}W")
            }
            .into(),
        );
        s.set_gpu_watt_text(
            if p.gpu_measured {
                format!("{gpu_w}W")
            } else {
                format!("~{gpu_w}W")
            }
            .into(),
        );
        s.set_other_watt_text(format!("{oth_w}W").into());
        s.set_total_watt_text(
            if measured_tot {
                format!("{tot_w} W")
            } else {
                format!("~{tot_w} W")
            }
            .into(),
        );
        s.set_collapsed_watt_text(
            if measured_tot {
                format!("{tot_w}W")
            } else {
                format!("~{tot_w}W")
            }
            .into(),
        );
        s.set_peak_watt_text(
            if measured_tot {
                format!("Đỉnh: {peak_w}W")
            } else {
                format!("Đỉnh: ~{peak_w}W")
            }
            .into(),
        );
        s.set_psu_meta_text(
            if p.on_battery {
                format!("PIN · {}% tải", p.psu_load_pct.round() as i32)
            } else {
                format!("PSU {}W · {}% tải", p.psu_watts, p.psu_load_pct.round() as i32)
            }
            .into(),
        );

        let denom = (p.psu_watts as f32).max(p.total_watts).max(1.0);
        s.set_pwr_cpu_ratio((p.cpu_watts / denom).clamp(0.0, 1.0));
        s.set_pwr_gpu_ratio((p.gpu_watts / denom).clamp(0.0, 1.0));
        s.set_pwr_other_ratio((p.other_watts / denom).clamp(0.0, 1.0));

        // CPU 2-line right meta: "4.6 GHz" / "12C · 16T"
        let cpu_clock = if p.cpu_ghz > 0.1 {
            format!("{:.1} GHz", p.cpu_ghz)
        } else {
            "Bộ xử lý".to_string()
        };
        let cpu_meta = match (snap.cpu_cores, self.threads) {
            (c, t) if c > 0 && t > c => format!("{c}C · {t}T"),
            (c, _) if c > 0 => format!("{c}C"),
            (_, t) if t > 0 => format!("{t}T"),
            _ => "x64".to_string(),
        };
        s.set_cpu_sub_text(cpu_clock.into());
        s.set_cpu_cores_text(cpu_meta.into());

        // GPU 2-line right meta: "2.4 GHz" / "68°C · RTX"
        let (gpu_top, gpu_bot) = match (p.gpu_ghz > 0.1, p.gpu_temp_c) {
            (true, Some(t)) => (format!("{:.1} GHz", p.gpu_ghz), format!("{t}°C · {}", p.gpu_tag)),
            (true, None) => (format!("{:.1} GHz", p.gpu_ghz), p.gpu_tag.clone()),
            (false, Some(t)) => (format!("{t}°C"), p.gpu_tag.clone()),
            (false, None) => (p.gpu_tag.clone(), "Đồ họa".to_string()),
        };
        s.set_gpu_clock_text(gpu_top.into());
        s.set_gpu_sub_text(gpu_bot.into());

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
