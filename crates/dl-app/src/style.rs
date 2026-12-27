//! Calm Libadwaita CSS for Sadeem Downloader.
//! Uses Sadeem Burgundy (#7a1c33) strictly for primary actions and active progress accents;
//! all panels, selections, and cards stay calm neutral Libadwaita surfaces.

pub const APP_CSS: &str = r#"
.sadeem-primary-btn {
    background-color: #7a1c33;
    color: #ffffff;
    font-weight: 600;
}
.sadeem-primary-btn:hover {
    background-color: #8f223d;
}
.sadeem-primary-btn:active {
    background-color: #651629;
}

.sadeem-dl-row {
    padding: 10px 14px;
    border-radius: 10px;
}

.sadeem-dl-title {
    font-weight: 600;
    font-size: 13.5px;
}

.sadeem-dl-meta {
    font-size: 11.5px;
    opacity: 0.72;
}

.sadeem-dl-error {
    font-size: 11.5px;
    color: @error_color;
}

.sadeem-dl-progress progress {
    background-color: #7a1c33;
    border-radius: 99px;
    min-height: 6px;
}
.sadeem-dl-progress trough {
    border-radius: 99px;
    min-height: 6px;
}

.sadeem-badge {
    font-size: 10.5px;
    font-weight: 600;
    padding: 2px 8px;
    border-radius: 99px;
    background-color: alpha(currentColor, 0.08);
}

.sadeem-badge-ok {
    color: @success_color;
    background-color: alpha(@success_color, 0.14);
}

.sadeem-badge-accent {
    color: #ffffff;
    background-color: #7a1c33;
}

.sadeem-inspector-card {
    padding: 12px;
    border-radius: 12px;
    background-color: alpha(currentColor, 0.04);
    border: 1px solid alpha(currentColor, 0.08);
}

.sadeem-status-bar {
    padding: 6px 14px;
    border-top: 1px solid alpha(currentColor, 0.09);
    font-size: 11.5px;
    opacity: 0.85;
}
"#;
