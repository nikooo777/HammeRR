use slint::ComponentHandle;

use crate::*;

/// Windows that ask before assistive technology uses one of their controls and
/// before a slider or a number box changes its value.
pub(crate) trait AssistiveWindow: ComponentHandle {
    fn on_assistive_press(&self, refused: impl Fn() -> bool + 'static);
    fn on_slider_grab(&self, refused: impl Fn(bool) -> bool + 'static);
    fn on_slider_step(&self, refused: impl Fn(bool) -> bool + 'static);
    fn on_number_change(&self, refused: impl Fn(bool) -> bool + 'static);
    fn on_number_key(&self, refused: impl Fn(bool) -> bool + 'static);
    fn on_number_text(&self, refused: impl Fn(slint::SharedString, bool) -> bool + 'static);
    fn on_number_focus(&self, focused: impl Fn() + 'static);
}

macro_rules! assistive_windows {
    ($press:ident, $drag:ident: $($window:ident),* $(,)?) => {
        $(impl AssistiveWindow for $window {
            fn on_assistive_press(&self, refused: impl Fn() -> bool + 'static) {
                self.global::<$press>().on_refused(refused);
            }

            fn on_slider_grab(&self, refused: impl Fn(bool) -> bool + 'static) {
                self.global::<$drag>().on_refuses_grab(refused);
            }

            fn on_slider_step(&self, refused: impl Fn(bool) -> bool + 'static) {
                self.global::<$drag>().on_refuses_step(refused);
            }

            fn on_number_change(&self, refused: impl Fn(bool) -> bool + 'static) {
                self.global::<$drag>().on_refuses_number(refused);
            }

            fn on_number_key(&self, refused: impl Fn(bool) -> bool + 'static) {
                self.global::<$drag>().on_refuses_number_key(refused);
            }

            fn on_number_text(&self, refused: impl Fn(slint::SharedString, bool) -> bool + 'static) {
                self.global::<$drag>().on_refuses_text(refused);
            }

            fn on_number_focus(&self, focused: impl Fn() + 'static) {
                self.global::<$drag>().on_number_focused(focused);
            }
        })*
    };
}

assistive_windows! {
    AssistivePress, SliderDrag:
    AppWindow,
    ArrangementWindow,
    AtlasWindow,
    BulkEntitiesWindow,
    BulkRenameWindow,
    ChecksWindow,
    ColorCorrectionWindow,
    ColorWindow,
    CompileRegionWindow,
    ConnectionBatchWindow,
    ConnectionWindow,
    ContentProfilesWindow,
    ContentRefreshWindow,
    ContextWindow,
    CubemapFacesWindow,
    DetailDictionaryWindow,
    EntityGalleryWindow,
    EntityGraphWindow,
    EntityWindow,
    ExternalComparisonWindow,
    FogWindow,
    GameLogWindow,
    HistoryWindow,
    InstanceContentsWindow,
    InstanceExtractionWindow,
    InstanceReferenceWindow,
    LayersWindow,
    LinkedPathWindow,
    MaterialReplaceWindow,
    MaterialSourceWindow,
    MaterialWindow,
    MeasurementsWindow,
    ModelAnimationWindow,
    ModelBrowserWindow,
    ModelWindow,
    ObjectGroupsWindow,
    OpenDocumentsWindow,
    ParticleBrowserWindow,
    PlayerCurrentWindow,
    PointfileWindow,
    PortableMapWindow,
    PrefabsWindow,
    PreferencesWindow,
    PropertiesWindow,
    RecentMapsWindow,
    RecoveryWindow,
    ReferenceImagesWindow,
    RenameWindow,
    ReportWindow,
    RopePreviewWindow,
    SavedViewsWindow,
    Sky3dWindow,
    SkyAssetsWindow,
    SoundBrowserWindow,
    StatisticsWindow,
    WorkingRegionWindow,
    WorkspaceWindow,
}

assistive_windows! {
    BuildAssistivePress, BuildSliderDrag:
    BakedLightmapsWindow,
    BakedPropSamplesWindow,
    BakedPropVerticesWindow,
    BakedSurfacesWindow,
    CompileWindow,
    CompiledDetailsWindow,
    CompiledLightsWindow,
    CompiledVisibilityWindow,
    NativeViewWindow,
}
