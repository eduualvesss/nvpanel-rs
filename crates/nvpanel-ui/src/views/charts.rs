//! Re-export de compatibilidade: os widgets Canvas agora vivem em `crate::widgets`.

pub use crate::widgets::{
    apply_color_preview_rgb, effective_vf_khz, map_to_plot, vf_chart_bounds, ChartCaches,
    ColorPreviewCanvas, FanDragState, InteractiveFanCurveChart, InteractiveVfCurveChart,
    MonitorDiagramCanvas, RealtimeLineChart, VfChartBounds, VfDragState,
};
