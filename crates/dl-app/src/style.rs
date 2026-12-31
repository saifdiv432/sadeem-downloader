//! Calm Libadwaita CSS for Sadeem Downloader.
//! Uses semantic @accent_bg_color / @accent_fg_color tokens so Sadeem Settings accent choices apply live.

pub const APP_CSS: &str = r#"
.sadeem-primary-btn {
    background-color: @accent_bg_color;
    color: @accent_fg_color;
    border-radius: 10px;
    font-weight: 600;
}
.sadeem-primary-btn:hover {
    background-color: shade(@accent_bg_color, 1.10);
}
.sadeem-primary-btn:active {
    background-color: shade(@accent_bg_color, 0.90);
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
    background-color: @accent_bg_color;
    border-radius: 6px;
    min-height: 6px;
}
.sadeem-dl-progress trough {
    border-radius: 6px;
    min-height: 6px;
}

.sadeem-badge {
    font-size: 10.5px;
    font-weight: 600;
    padding: 2px 8px;
    border-radius: 6px;
    background-color: alpha(currentColor, 0.08);
}

.sadeem-badge-ok {
    color: @success_color;
    background-color: alpha(@success_color, 0.14);
}

.sadeem-badge-accent {
    color: @accent_fg_color;
    background-color: @accent_bg_color;
}

.sadeem-inspector-card {
    padding: 12px;
    border-radius: 14px;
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
