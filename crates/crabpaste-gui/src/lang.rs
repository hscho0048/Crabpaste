#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Ko,
    En,
}

impl Lang {
    pub fn toggle_label(&self) -> &'static str {
        match self {
            Lang::Ko => "English",
            Lang::En => "한국어",
        }
    }

    pub fn gui_started(&self) -> &'static str {
        match self {
            Lang::Ko => "Crabpaste GUI가 시작되었습니다.",
            Lang::En => "Crabpaste GUI has started.",
        }
    }

    pub fn minimize_to_tray_notice(&self) -> &'static str {
        match self {
            Lang::Ko => "창을 닫으면 종료 대신 트레이로 최소화됩니다.",
            Lang::En => "Closing the window minimizes to tray instead of exiting.",
        }
    }

    pub fn tray_init_failed(&self, err: &str) -> String {
        match self {
            Lang::Ko => format!("트레이 초기화 실패: {err}"),
            Lang::En => format!("Tray initialization failed: {err}"),
        }
    }

    pub fn error_prefix(&self, err: &str) -> String {
        match self {
            Lang::Ko => format!("오류: {err}"),
            Lang::En => format!("Error: {err}"),
        }
    }

    pub fn btn_generate_pair_code(&self) -> &'static str {
        match self {
            Lang::Ko => "페어링 코드 생성",
            Lang::En => "Generate Pairing Code",
        }
    }

    pub fn pair_code_generated(&self, code: &str) -> String {
        match self {
            Lang::Ko => format!("새 페어링 코드를 만들었습니다: {code}"),
            Lang::En => format!("New pairing code created: {code}"),
        }
    }

    pub fn btn_refresh(&self) -> &'static str {
        match self {
            Lang::Ko => "새로고침",
            Lang::En => "Refresh",
        }
    }

    pub fn btn_hide_to_tray(&self) -> &'static str {
        match self {
            Lang::Ko => "트레이로 숨기기",
            Lang::En => "Hide to Tray",
        }
    }

    pub fn btn_exit(&self) -> &'static str {
        match self {
            Lang::Ko => "종료",
            Lang::En => "Exit",
        }
    }

    pub fn ttl_label(&self) -> &'static str {
        match self {
            Lang::Ko => "TTL (초)",
            Lang::En => "TTL (s)",
        }
    }

    pub fn heading_my_device(&self) -> &'static str {
        match self {
            Lang::Ko => "내 기기",
            Lang::En => "My Device",
        }
    }

    pub fn lbl_name(&self) -> &'static str {
        match self {
            Lang::Ko => "이름:",
            Lang::En => "Name:",
        }
    }

    pub fn lbl_local_api(&self) -> &'static str {
        match self {
            Lang::Ko => "로컬 API:",
            Lang::En => "Local API:",
        }
    }

    pub fn lbl_listening(&self) -> &'static str {
        match self {
            Lang::Ko => "리스닝:",
            Lang::En => "Listening:",
        }
    }

    pub fn lbl_image_sharing(&self) -> &'static str {
        match self {
            Lang::Ko => "이미지 공유:",
            Lang::En => "Image Sharing:",
        }
    }

    pub fn on(&self) -> &'static str {
        match self {
            Lang::Ko => "켜짐",
            Lang::En => "On",
        }
    }

    pub fn off(&self) -> &'static str {
        match self {
            Lang::Ko => "꺼짐",
            Lang::En => "Off",
        }
    }

    pub fn lbl_poll_interval(&self) -> &'static str {
        match self {
            Lang::Ko => "폴링 간격:",
            Lang::En => "Poll Interval:",
        }
    }

    pub fn lbl_active_pair_code(&self) -> &'static str {
        match self {
            Lang::Ko => "활성 페어링 코드",
            Lang::En => "Active Pairing Code",
        }
    }

    pub fn pair_code_display(&self, code: &str, remaining: u64) -> String {
        match self {
            Lang::Ko => format!("{code}  (남은 시간: {remaining}초)"),
            Lang::En => format!("{code}  (remaining: {remaining}s)"),
        }
    }

    pub fn loading_status(&self) -> &'static str {
        match self {
            Lang::Ko => "상태를 불러오는 중입니다.",
            Lang::En => "Loading status...",
        }
    }

    pub fn heading_pair_new_device(&self) -> &'static str {
        match self {
            Lang::Ko => "새 기기 페어링",
            Lang::En => "Pair New Device",
        }
    }

    pub fn pair_target_hint_label(&self) -> &'static str {
        match self {
            Lang::Ko => "타겟에는 device id, device name 또는 host:port 를 넣을 수 있습니다.",
            Lang::En => "Target can be device id, device name, or host:port.",
        }
    }

    pub fn lbl_target(&self) -> &'static str {
        match self {
            Lang::Ko => "타겟",
            Lang::En => "Target",
        }
    }

    pub fn target_placeholder(&self) -> &'static str {
        match self {
            Lang::Ko => "pc-2 또는 192.168.0.20:45811",
            Lang::En => "pc-2 or 192.168.0.20:45811",
        }
    }

    pub fn lbl_code(&self) -> &'static str {
        match self {
            Lang::Ko => "코드",
            Lang::En => "Code",
        }
    }

    pub fn code_placeholder(&self) -> &'static str {
        match self {
            Lang::Ko => "6자리",
            Lang::En => "6 digits",
        }
    }

    pub fn btn_pair(&self) -> &'static str {
        match self {
            Lang::Ko => "페어링",
            Lang::En => "Pair",
        }
    }

    pub fn enter_target_and_code(&self) -> &'static str {
        match self {
            Lang::Ko => "타겟과 코드를 모두 입력하세요.",
            Lang::En => "Please enter both target and code.",
        }
    }

    pub fn paired_with(&self, name: &str) -> String {
        match self {
            Lang::Ko => format!("{name} 와 페어링되었습니다."),
            Lang::En => format!("Paired with {name}."),
        }
    }

    pub fn heading_discovered_devices(&self) -> &'static str {
        match self {
            Lang::Ko => "같은 LAN에서 발견된 기기",
            Lang::En => "Devices on the Same LAN",
        }
    }

    pub fn no_devices_discovered(&self) -> &'static str {
        match self {
            Lang::Ko => "아직 발견된 기기가 없습니다.",
            Lang::En => "No devices discovered yet.",
        }
    }

    pub fn image_support(&self) -> &'static str {
        match self {
            Lang::Ko => "이미지 지원",
            Lang::En => "Image Support",
        }
    }

    pub fn text_only(&self) -> &'static str {
        match self {
            Lang::Ko => "텍스트 전용",
            Lang::En => "Text Only",
        }
    }

    pub fn btn_set_as_target(&self) -> &'static str {
        match self {
            Lang::Ko => "타겟으로 넣기",
            Lang::En => "Set as Target",
        }
    }

    pub fn heading_paired_devices(&self) -> &'static str {
        match self {
            Lang::Ko => "페어링된 기기",
            Lang::En => "Paired Devices",
        }
    }

    pub fn no_paired_devices(&self) -> &'static str {
        match self {
            Lang::Ko => "페어링된 기기가 없습니다.",
            Lang::En => "No paired devices.",
        }
    }

    pub fn btn_delete(&self) -> &'static str {
        match self {
            Lang::Ko => "삭제",
            Lang::En => "Delete",
        }
    }

    pub fn heading_local_settings(&self) -> &'static str {
        match self {
            Lang::Ko => "로컬 설정",
            Lang::En => "Local Settings",
        }
    }

    pub fn settings_description(&self) -> &'static str {
        match self {
            Lang::Ko => "이 섹션은 state.json 을 갱신합니다. 폴링 간격과 mDNS 광고 반영은 재시작 후 완전히 적용됩니다.",
            Lang::En => "This section updates state.json. Poll interval and mDNS changes take full effect after restart.",
        }
    }

    pub fn lbl_device_name(&self) -> &'static str {
        match self {
            Lang::Ko => "기기 이름",
            Lang::En => "Device Name",
        }
    }

    pub fn lbl_poll_interval_ms(&self) -> &'static str {
        match self {
            Lang::Ko => "폴링 간격(ms)",
            Lang::En => "Poll Interval (ms)",
        }
    }

    pub fn checkbox_enable_images(&self) -> &'static str {
        match self {
            Lang::Ko => "이미지 공유 사용",
            Lang::En => "Enable Image Sharing",
        }
    }

    pub fn btn_save_settings(&self) -> &'static str {
        match self {
            Lang::Ko => "설정 저장",
            Lang::En => "Save Settings",
        }
    }

    pub fn poll_interval_must_be_number(&self) -> &'static str {
        match self {
            Lang::Ko => "폴링 간격은 숫자로 입력해야 합니다.",
            Lang::En => "Poll interval must be a number.",
        }
    }

    pub fn heading_recent_status(&self) -> &'static str {
        match self {
            Lang::Ko => "최근 상태",
            Lang::En => "Recent Status",
        }
    }

    pub fn no_messages_yet(&self) -> &'static str {
        match self {
            Lang::Ko => "아직 메시지가 없습니다.",
            Lang::En => "No messages yet.",
        }
    }

    pub fn notif_title(&self) -> &'static str {
        "Crabpaste"
    }

    pub fn notif_text_received(&self, from: &str) -> String {
        match self {
            Lang::Ko => format!("{from} 에서 텍스트가 복사되었습니다"),
            Lang::En => format!("Text copied from {from}"),
        }
    }

    pub fn notif_image_received(&self, from: &str) -> String {
        match self {
            Lang::Ko => format!("{from} 에서 이미지가 복사되었습니다"),
            Lang::En => format!("Image copied from {from}"),
        }
    }
}
