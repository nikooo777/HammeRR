use std::sync::MutexGuard;

use editor_core::session::outside_changes::CHANGED_JUST_NOW;

use slint::winit_030::winit::window::WindowId;

use super::*;

/// Shows a changed draft or selection in the windows of a map, also while another map is in front.
pub(super) fn follow(ui: &SharedUi) {
    let shared = session_of(ui);
    if let Ok(session) = shared.try_lock() {
        show(ui, session);
    }
    if let Ok(mut owner) = ui.try_borrow_mut() {
        owner.seen_changes.dialog_refusal.stay();
    }
}

pub(super) fn show_now(ui: &SharedUi) {
    let shared = session_of(ui);
    show(ui, lock(&shared));
}

fn show(ui: &SharedUi, mut session: MutexGuard<'_, Session>) {
    let Ok(mut owner) = ui.try_borrow_mut() else {
        return;
    };
    follow_links(&mut owner, &mut session);
    let changes = session.outside_changes();
    if owner.seen_changes.windows_show_other_values(changes) {
        if let Some(builds) = &owner.compile_status {
            builds.refresh_visible(&session);
        }
        if let Some(colors) = &owner.color_correction {
            colors.follow(&mut session);
        }
        if let Some(sounds) = &owner.sounds {
            sounds.refresh_playback(&mut session);
        }
        if let Some(fog) = &owner.fog {
            fog.follow(&session);
        }
        if let Some(ropes) = &owner.ropes {
            ropes.follow(&mut session);
        }
        if let Some(comparison) = &owner.external_comparison {
            comparison.follow(&mut session);
        }
        if let Some(sky) = &owner.sky3d
            && sky.window.window().is_visible()
        {
            sky.refresh(&mut session);
        }
        refresh_palettes(&owner, &session);
        owner.seen_changes.windows_follow_values(changes);
    }
    if !owner.seen_changes.windows_are_behind(changes) {
        return;
    }
    refresh_palettes(&owner, &session);
    refresh(&owner, &mut session);
    session.set_drafts_shown();
    owner.seen_changes.windows_follow(changes);
    let replaced = session.take_replaced_drafts();
    let types_for_other =
        |panel: &ShownPanel| panel.kinds.iter().any(|kind| replaced.contains(kind));
    if let Some(window) = find(&owner, |panel| panel.has_keyboard())
        && types_for_other(&window)
        && let Some(id) = window.panel.id()
    {
        owner.seen_changes.typed_draft_was_replaced(id);
    }
    let windows = owner.draft_windows.clone();
    drop(owner);
    drop(session);
    for follower in windows {
        (follower.refresh)();
    }
}

/// What these windows tell about links also depends on the files of instances,
/// which change without an edit.
pub(super) fn follow_links(ui: &mut Ui, session: &mut Session) {
    fn shown<W: ComponentHandle>(window: Option<&W>) -> Option<&W> {
        window.filter(|window| window.window().is_visible())
    }
    let connections = shown(ui.connection_window.as_ref());
    let batch = shown(ui.connection_batch_window.as_ref());
    let rename = shown(ui.rename_window.as_ref());
    let renames = shown(ui.bulk_rename.as_ref().map(|form| &form.window));
    let checks = shown(ui.checks_window.as_ref());
    let shows_links = connections.is_some()
        || batch.is_some()
        || rename.is_some()
        || renames.is_some()
        || checks.is_some();
    if !shows_links {
        return;
    }
    let links = (
        session.connection_serial(),
        session.scene_serial(),
        session.definitions_serial(),
        session.instances_serial(),
    );
    let seen = ui.seen_links;
    if links == seen {
        return;
    }
    if let Some(window) = connections {
        connection_ui::refresh(window, session);
    }
    if let Some(window) = batch {
        connection_ui::refresh_batch(window, session);
    }
    if links.3 != seen.3 {
        if let Some(window) = rename {
            rename_ui::refresh(window, session);
        }
        if let Some(form) = ui.bulk_rename.as_ref().filter(|_| renames.is_some()) {
            form.refresh(session);
        }
        if let Some(window) = checks {
            checks_ui::refresh(window, session);
        }
    }
    ui.seen_links = links;
}

type WeakPanel = Rc<dyn Fn() -> Option<Box<dyn DraftPanel>>>;

/// A window that shows a draft or parts of the map.
pub(super) trait DraftPanel {
    fn weak(&self) -> WeakPanel;
    fn id(&self) -> Option<WindowId>;
    fn has_keyboard(&self) -> bool;
    fn message(&self) -> slint::SharedString;
    fn show_message(&self, message: slint::SharedString);
}

macro_rules! draft_panels {
    ($($window:ty: $message:ident, $show_message:ident);* $(;)?) => {
        $(impl DraftPanel for $window {
            fn weak(&self) -> WeakPanel {
                let window = self.as_weak();
                Rc::new(move || Some(Box::new(window.upgrade()?)))
            }

            fn id(&self) -> Option<WindowId> {
                pointer_lock::window_id(self.window())
            }

            fn has_keyboard(&self) -> bool {
                pointer_lock::window_focused(self.window())
            }

            fn message(&self) -> slint::SharedString {
                self.$message()
            }

            fn show_message(&self, message: slint::SharedString) {
                self.$show_message(message);
            }
        })*
    };
}

draft_panels! {
    ConnectionWindow: get_message, set_message;
    ConnectionBatchWindow: get_message, set_message;
    ChecksWindow: get_message, set_message;
    ContextWindow: get_message, set_message;
    PropertiesWindow: get_message, set_message;
    RenameWindow: get_message, set_message;
    crate::BulkRenameWindow: get_status, set_status;
    crate::BulkEntitiesWindow: get_message, set_message;
    crate::ObjectGroupsWindow: get_message, set_message;
    crate::LayersWindow: get_message, set_message;
    crate::CompileRegionWindow: get_message, set_message;
    crate::LinkedPathWindow: get_message, set_message;
    crate::CubemapFacesWindow: get_message, set_message;
    crate::MeasurementsWindow: get_message, set_message;
    crate::ModelBrowserWindow: get_message, set_message;
    crate::ParticleBrowserWindow: get_message, set_message;
    crate::SoundBrowserWindow: get_message, set_message;
    crate::EntityGalleryWindow: get_message, set_message;
    crate::ModelAnimationWindow: get_message, set_message;
    crate::ArrangementWindow: get_message, set_message;
    crate::InstanceReferenceWindow: get_message, set_message;
    crate::InstanceContentsWindow: get_message, set_message;
    crate::InstanceExtractionWindow: get_message, set_message;
    crate::HistoryWindow: get_message, set_message;
    ReportWindow: get_message, set_message;
    PointfileWindow: get_message, set_message;
    crate::EntityGraphWindow: get_message, set_message;
    crate::MaterialReplaceWindow: get_message, set_message;
}

/// A window with its own way to follow the map.
#[derive(Clone)]
pub(super) struct Follower {
    kinds: &'static [&'static str],
    panel: WeakPanel,
    refresh: Rc<dyn Fn()>,
}

impl Follower {
    pub(super) fn new(
        window: &impl DraftPanel,
        kinds: &'static [&'static str],
        refresh: Rc<dyn Fn()>,
    ) -> Self {
        Self {
            kinds,
            panel: window.weak(),
            refresh,
        }
    }
}

pub(super) struct ShownPanel {
    kinds: &'static [&'static str],
    panel: Box<dyn DraftPanel>,
}

const REFUSAL_STAYS: Duration = Duration::from_secs(1);

struct Covered {
    panel: WeakPanel,
    message: slint::SharedString,
    since: Instant,
}

/// A refusal covers the message of a window until the next accepted press.
#[derive(Default)]
pub(super) struct ShownRefusal(Option<Covered>);

impl ShownRefusal {
    pub(super) fn show(&mut self, window: &ShownPanel) {
        let message = window.panel.message();
        if message == CHANGED_JUST_NOW {
            if let Some(covered) = &mut self.0 {
                covered.since = Instant::now();
            }
            return;
        }
        self.uncover();
        window.panel.show_message(CHANGED_JUST_NOW.into());
        self.0 = Some(Covered {
            panel: window.panel.weak(),
            message,
            since: Instant::now(),
        });
    }

    /// The change that caused the refusal also refreshes the window, sometimes later.
    fn stay(&mut self) {
        let Some(covered) = &mut self.0 else { return };
        if covered.since.elapsed() >= REFUSAL_STAYS {
            return;
        }
        let Some(panel) = (covered.panel)() else {
            return;
        };
        let message = panel.message();
        if message != CHANGED_JUST_NOW {
            covered.message = message;
            panel.show_message(CHANGED_JUST_NOW.into());
        }
    }

    pub(super) fn clear(&mut self, window: &ShownPanel) {
        self.uncover();
        if window.panel.message() == CHANGED_JUST_NOW {
            window.panel.show_message(slint::SharedString::default());
        }
    }

    fn uncover(&mut self) {
        let Some(covered) = self.0.take() else {
            return;
        };
        if let Some(panel) = (covered.panel)()
            && panel.message() == CHANGED_JUST_NOW
        {
            panel.show_message(covered.message);
        }
    }
}

pub(super) fn with_id(ui: &Ui, id: WindowId) -> Option<ShownPanel> {
    find(ui, |panel| panel.id() == Some(id))
}

/// A window that shows a draft or parts of the map.
fn find(ui: &Ui, accepts: impl Fn(&dyn DraftPanel) -> bool) -> Option<ShownPanel> {
    macro_rules! find_focused {
        (@window $ui:ident, $window:ident) => {
            $ui.$window.as_ref()
        };
        (@window $ui:ident, $controller:ident.window) => {
            $ui.$controller.as_ref().map(|controller| &controller.window)
        };
        ($($kinds:expr => $($window:ident).+;)*) => {
            $(if let Some(window) = find_focused!(@window ui, $($window).+)
                && accepts(window)
            {
                return Some(ShownPanel {
                    kinds: $kinds,
                    panel: Box::new(window.clone_strong()),
                });
            })*
        };
    }
    find_focused!(
        &["connections"] => connection_window;
        &["connections"] => connection_batch_window;
        &["map_fix"] => checks_window;
        &["context"] => context_window;
        &["properties"] => properties_window;
        &["rename"] => rename_window;
        &["rename"] => bulk_rename.window;
        &["bulk_entities"] => bulk_entities.window;
        &["groups"] => object_groups.window;
        &["layers"] => layers.window;
        &["compile_region"] => compile_region.window;
        &["linked_path"] => linked_path.window;
        &["cubemap_bindings"] => cubemap.window;
        &["measurement"] => measurements.window;
        &["model_choice"] => model_browser.window;
        &["particle_choice"] => particles.window;
        &["sound_choice"] => sounds.window;
        &["entity_gallery"] => entity_gallery.window;
        &["model_animation"] => model_animation.window;
        &[] => history.window;
        &[] => report_window;
        &[] => pointfile_window;
        &[] => entity_graph.window;
        &[] => material_replace.window;
    );
    ui.draft_windows.iter().find_map(|follower| {
        let panel = (follower.panel)()?;
        accepts(&*panel).then_some(ShownPanel {
            kinds: follower.kinds,
            panel,
        })
    })
}

/// The map has saved colors too, so its edits also change what the pickers list.
fn refresh_palettes(ui: &Ui, session: &Session) {
    let of_world = ui.property_pickers.as_ref().map(|pickers| &pickers.color);
    let pickers = ui.color_window.iter().chain(of_world);
    for picker in pickers.filter(|picker| picker.window().is_visible()) {
        color_ui::refresh_palette(picker, session);
    }
}

fn refresh(ui: &Ui, session: &mut Session) {
    let is_open = |window: &slint::Window| window.is_visible();
    if let Some(window) = ui.connection_window.as_ref()
        && is_open(window.window())
    {
        connection_ui::refresh(window, session);
    }
    if let Some(window) = ui.connection_batch_window.as_ref()
        && is_open(window.window())
    {
        connection_ui::refresh_batch(window, session);
    }
    if let Some(window) = ui.checks_window.as_ref()
        && is_open(window.window())
    {
        checks_ui::refresh(window, session);
    }
    if let Some(window) = ui.context_window.as_ref()
        && is_open(window.window())
    {
        context_ui::refresh(window, session);
    }
    if let Some(window) = ui.properties_window.as_ref()
        && is_open(window.window())
    {
        management_ui::follow_properties(window, session);
    }
    if let Some(window) = ui.rename_window.as_ref()
        && is_open(window.window())
    {
        rename_ui::refresh(window, session);
    }
    if let Some(window) = ui.report_window.as_ref()
        && is_open(window.window())
    {
        management_ui::refresh_report(window, session);
    }
    if let Some(gallery) = &ui.entity_gallery {
        gallery.follow(session);
    }
    if let Some(animation) = &ui.model_animation {
        animation.follow(session);
    }
    macro_rules! refresh_open {
        ($($controller:ident),*) => {
            $(if let Some(controller) = &ui.$controller
                && is_open(controller.window.window())
            {
                controller.refresh(session);
            })*
        };
    }
    refresh_open!(
        bulk_entities,
        bulk_rename,
        object_groups,
        layers,
        compile_region,
        linked_path,
        cubemap,
        measurements,
        model_browser,
        particles,
        sounds
    );
}
