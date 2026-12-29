#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashSet;
use std::io::{self, BufRead};
use std::sync::{Arc, Mutex};
use std::thread;

use tracing::{info, warn};
use win32_platform::monitor::{enumerate_monitors, Rect};
use win32_platform::taskbar::{
    set_native_taskbar_autohide, set_native_taskbar_visible, set_primary_work_area,
};
use win32_platform::window::{reflow_maximized_windows, set_window_cloaked};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
};

#[derive(Default)]
struct RecoveryState {
    cloaked_hwnds: HashSet<usize>,
    restore_taskbar: bool,
    orig_taskbar_autohide: bool,
    original_work_area: Option<Rect>,
}

fn main() {
    tracing_subscriber::fmt::init();

    let parent_pid: u32 = std::env::args()
        .skip_while(|a| a != "--parent-pid")
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            eprintln!("Usage: Macnux-Pro-watchdog --parent-pid <PID>");
            std::process::exit(2);
        });

    let state = Arc::new(Mutex::new(RecoveryState::default()));
    let reader_state = Arc::clone(&state);

    // Background thread reads live HWND cloak updates from parent stdin
    thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines().map_while(Result::ok) {
            let mut parts = line.split_whitespace();
            match (parts.next(), parts.next()) {
                (Some("CLOAK"), Some(raw)) => {
                    if let Ok(hwnd) = raw.parse::<usize>() {
                        if let Ok(mut guard) = reader_state.lock() {
                            guard.cloaked_hwnds.insert(hwnd);
                        }
                    }
                }
                (Some("UNCLOAK"), Some(raw)) => {
                    if let Ok(hwnd) = raw.parse::<usize>() {
                        if let Ok(mut guard) = reader_state.lock() {
                            guard.cloaked_hwnds.remove(&hwnd);
                        }
                    }
                }
                (Some("TASKBAR_HIDDEN"), Some(flag)) => {
                    if let Ok(mut guard) = reader_state.lock() {
                        guard.restore_taskbar = flag == "1";
                    }
                }
                (Some("TASKBAR_ORIG_AUTOHIDE"), Some(flag)) => {
                    if let Ok(mut guard) = reader_state.lock() {
                        guard.orig_taskbar_autohide = flag == "1";
                    }
                }
                (Some("WORKAREA"), Some(coords)) => {
                    let nums: Vec<i32> = coords
                        .split(',')
                        .filter_map(|s| s.parse::<i32>().ok())
                        .collect();
                    if nums.len() == 4 {
                        if let Ok(mut guard) = reader_state.lock() {
                            guard.original_work_area = Some(Rect {
                                left: nums[0],
                                top: nums[1],
                                right: nums[2],
                                bottom: nums[3],
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    });

    info!(parent_pid, "Watchdog armed; waiting on parent process handle");

    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) {
            Ok(handle) => {
                WaitForSingleObject(handle, INFINITE);
                let _ = CloseHandle(handle);
            }
            Err(err) => {
                warn!(?err, "Parent process already exited; executing immediate recovery");
            }
        }
    }

    // Guaranteed recovery on parent exit, panic, or forceful termination
    if let Ok(guard) = state.lock() {
        for &hwnd in &guard.cloaked_hwnds {
            let _ = set_window_cloaked(hwnd, false);
        }
        if guard.restore_taskbar {
            set_native_taskbar_autohide(guard.orig_taskbar_autohide);
            set_native_taskbar_visible(true);
        }
        if let Some(wa) = guard.original_work_area {
            set_primary_work_area(wa);
            if let Some(primary) = enumerate_monitors().into_iter().find(|m| m.is_primary) {
                reflow_maximized_windows(primary.handle, wa);
            }
        }
        info!(
            uncloaked = guard.cloaked_hwnds.len(),
            restored_taskbar = guard.restore_taskbar,
            "Crash-safe recovery complete"
        );
    };
}
