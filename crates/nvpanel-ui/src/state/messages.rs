//! Resultado de aplicacao em lote e enum `Message` do `nvpanel-ui`.

use crate::ipc::{DaemonSnapshot, KdeSnapshot};
use crate::state::forms::{
    Category, ColorChannelSelection, LogFilter, LogRecord, PollingInterval, Screen, ThreeDScope,
    TimingChoice, TopMenuKind,
};
use nvpanel_core::{
    ColorProfileTarget, ColorRangeKind, ColorSpaceKind, FanMode, GpuProfile, GpuTelemetry,
    PendingDisplayChange, VfPoint,
};

/// Resultado estruturado de `start_batch_apply`, preservando qualquer
/// confirmacao pendente de rollback de display retornada por `ApplyMode`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchApplyOutcome {
    pub done: Vec<String>,
    pub pending_display_change: Option<PendingDisplayChange>,
}

#[derive(Debug, Clone)]
pub enum Message {
    // --- Navegacao & Chrome do Shell ---
    SelectScreen(Screen),
    ToggleCategory(Category),
    ToggleTopMenu(TopMenuKind),
    CloseOverlays,
    QuickProfileSelected(String),
    ToggleFullscreenPlaceholder,
    QuitApp,

    // --- Rodape persistente (Applied vs Staged) ---
    ApplyStagedChanges,
    DiscardStagedChanges,
    DiscardFailedDomains,
    DismissApplyError,
    RestoreDefaultsStaged,
    DismissToast,

    // --- Ciclo de vida / Polling ---
    Tick,
    DaemonSnapshotLoaded(u64, u64, Result<Box<DaemonSnapshot>, String>),
    ForcedDaemonSnapshotLoaded(
        u64,
        crate::staged::TuningState,
        Result<Box<DaemonSnapshot>, String>,
    ),
    KdeSnapshotLoaded(u64, Result<KdeSnapshot, String>),
    TelemetryLoaded(u64, Result<GpuTelemetry, String>),
    VfCurveLoaded(u64, Result<Vec<VfPoint>, String>),
    VfCurveLoadedRequest(u64, u64, Result<Vec<VfPoint>, String>),
    PendingChangeLoaded(u64, Result<PendingDisplayChange, String>),
    LogsLoaded(u64, Result<Vec<LogRecord>, String>),
    ReconnectAll,
    ReconnectDaemon,
    ReconnectKde,
    ToggleTelemetryPause,
    ClearTelemetryHistory,
    SelectPollingInterval(PollingInterval),

    // --- Resultados de mutacoes em lote ---
    BatchApplyFinished(u64, Result<BatchApplyOutcome, (String, bool)>),

    // --- Tela 3: Clocks & Limite de Energia ---
    SelectQuickPreset(String),
    CoreOffsetChanged(i32),
    CoreOffsetInputChanged(String),
    MemOffsetChanged(i32),
    MemOffsetInputChanged(String),
    PowerLimitPercentChanged(f32),
    PowerLimitWattsChanged(f32),
    PowerLimitInputChanged(String),
    TempLimitChanged(u32),
    TempLimitInputChanged(String),
    TogglePersistBoot(bool),

    // --- Tela 4: Curva V/F ---
    VfPointSelected(usize),
    VfPointDragged(u8, i32),
    VfPointStepDeltaKhz(i32),
    VfShiftAllKhz(i32),
    VfCapMvInputChanged(String),
    VfCapMhzInputChanged(String),
    VfFillCapFromSelected,
    VfFlattenFrom {
        v_cap_mv: u32,
        f_cap_khz: Option<u32>,
    },
    VfFlattenConfigured,
    VfFlattenFrom900Mv,
    VfResetCurve,

    // --- Tela 5: Controle de Ventoinhas ---
    FanModeSelected(FanMode),
    ManualFanSpeedChanged(u8),
    ToggleZeroRpm(bool),
    FanCurveNodeDragged(usize, u8, u8),
    FanHysteresisChanged(u8),
    FanUpdateIntervalSelected(u32),
    FanCriticalTempChanged(u8),

    // --- Tela 6: Mudar Resolucao ---
    SelectOutput(String),
    SelectMode(String),
    SelectRefreshForCurrentRes(String),
    ToggleCustomModeForm,
    CustomWidthChanged(String),
    CustomHeightChanged(String),
    CustomRefreshChanged(String),
    CustomTimingSelected(TimingChoice),
    AddCustomMode,
    CustomModeAdded(Result<(), String>),
    RemoveCustomMode(u32),
    CustomModeRemoved(Result<(), String>),
    ConfirmDisplayChange,
    RevertDisplayChange,
    DisplayChangeActionFinished(Result<(), String>),
    CopyGamescopeCommand(String),

    // --- Tela 7: Ajustar Cor da Area de Trabalho ---
    SelectColorTarget(ColorProfileTarget),
    SelectColorChannel(ColorChannelSelection),
    VibranceChanged(i32),
    CalibrationGammaChanged(f32),
    CalibrationBrightnessChanged(f32),
    CalibrationContrastChanged(f32),
    ColorSpaceSelected(ColorSpaceKind),
    ColorRangeSelected(ColorRangeKind),
    ReapplySavedColor,
    SavedColorReapplied(Result<u32, String>),
    ResetDesktopColorStaged,

    // --- Tela 8: Gerenciar Configuracoes 3D ---
    SelectThreeDScope(ThreeDScope),
    SelectThreeDProgram(String),
    ThreeDProgramLoaded(u64, u64, Result<Box<GpuProfile>, String>),
    SelectThreeDRow(String),
    SetThreeDOption(String, String),
    SaveProgramThreeD,

    // --- Tela 9: Perfis por Aplicativo ---
    QuickProfileLoaded(u64, u64, Result<Box<GpuProfile>, String>),
    SelectProfile(String),
    ProfileDetailLoaded(u64, u64, Option<u64>, Result<Box<GpuProfile>, String>),
    OpenNewProfileModal,
    CloseNewProfileModal,
    ModalProfileNameChanged(String),
    ModalProfileExecChanged(String),
    ModalProfilePresetChanged(String),
    ModalProfileVibranceChanged(String),
    ModalProfileAutoSwitchToggled(bool),
    ModalProfileGamescopeToggled(bool),
    ConfirmCreateProfile,
    InspectorAutoSwitchToggled(bool),
    InspectorExecChanged(String),
    InspectorPresetChanged(String),
    InspectorCoreOffsetChanged(i32),
    InspectorMemOffsetChanged(i32),
    InspectorPowerLimitWattsChanged(f32),
    InspectorTempLimitChanged(u32),
    InspectorFanModeChanged(FanMode),
    InspectorHasVibranceToggled(bool),
    InspectorVibranceChanged(i32),
    InspectorGamescopeToggled(bool),
    InspectorGamescopeWidthChanged(String),
    InspectorGamescopeHeightChanged(String),
    InspectorGamescopeHzChanged(String),
    InspectorGamescopeStretchToggled(bool),
    SaveSelectedProfileChanges,
    ApplySelectedProfileNow,
    SetSelectedProfileAsBoot,
    RequestDeleteProfile(String),
    CancelDeleteProfile,
    ConfirmDeleteProfile(String),
    ReleaseLease(String),
    CopyLaunchCommand(String),
    ProfileAppliedFinished(u64, String, Result<(), String>),
    ProfileMutationFinished {
        epoch: u64,
        ok_msg: String,
        refresh_selected: bool,
        expected_inspector_rev: Option<u64>,
        deleted_profile: Option<String>,
        res: Result<(), String>,
    },
    LeaseReleased(u64, Result<(), String>),

    // --- Tela 10: Servico nvpaneld & Logs ---
    SelectLogFilter(LogFilter),
    ClearLogs,
    RefreshLogs,
    ExportDiagnostics,
    CopyDiagnosticsReport,
    CopyRecoveryGuide,
    ClipboardCopied(String),

    // --- Auxiliar ---
    NoOp,
}
