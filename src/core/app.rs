//! Application context and lifecycle

use crate::core::action::{ActionHandler, ActionId, ActionOutcome, Keymap};
use crate::core::app_handle::{AppHandle, AppUpdateQueue};
use crate::core::effects::Effects;
use crate::core::entity::{Entity, EntityId, EntityStore};
use crate::core::executor::{BackgroundExecutor, ForegroundExecutor};
use crate::core::foreground::{AnimationFrameRequests, ForegroundQueue, FrameTiming};
use crate::core::geometry::Size;
use crate::core::text_editing::MemoryClipboard;
use crate::core::view::{
    ChildView, NotifiedViews, View, ViewContext, ViewNotifier, ViewPlacement, ViewUpdates,
};

mod clipboard;
mod devtools;
mod focus;
#[cfg(feature = "hot-reload")]
mod hot_reload;
mod images;
mod listener_updates;
mod menus;
mod prompts;
mod release;
mod rows;
mod update;

pub use rows::Row;

pub(crate) use clipboard::SharedClipboard;
pub(crate) use focus::FocusRequest;
pub use images::ImageAsset;

#[cfg(any(all(target_os = "macos", feature = "metal"), feature = "winit"))]
use crate::core::window::WindowId;
use crate::core::window::WindowOptions;
use crate::core::windows::Windows;
use crate::devtools::DevtoolsFlags;
use crate::elements::Element;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;

/// The main application context - owns all state
pub struct AppContext {
    pub(crate) entities: EntityStore,
    /// Frame state of the window whose frame runs now. The other windows keep
    /// theirs in [`Self::windows`] until they are activated.
    pub(crate) frame: WindowFrameState,
    pub(crate) windows: Windows,
    pub(crate) running: bool,
    keymap: Keymap,
    /// In memory until a native runner installs the system clipboard.
    clipboard: SharedClipboard,
    menus: menus::MenuState,
    path_prompts: Vec<crate::core::prompt::PathPrompt>,
    app_action_handlers: Vec<Box<dyn ActionHandler>>,
    update_queue: Arc<AppUpdateQueue>,
    pub(crate) effects: Effects,
    pub(crate) foreground_tasks: ForegroundExecutor,
    pub(crate) background: BackgroundExecutor,
    pub(crate) foreground: ForegroundQueue,
    pub(crate) animation_frames: AnimationFrameRequests,
    /// Frames asked for at a time, the earliest for each entity.
    pub(crate) timed_frames: HashMap<EntityId, std::time::Instant>,
    pub(crate) frame_timing: FrameTiming,
    /// Views placed in trees with [`crate::elements::view`], by entity.
    child_views: HashMap<EntityId, Box<dyn ChildView>>,
    /// Child views their listeners notified since the last frame.
    notified_views: NotifiedViews,
    /// The placement shared by the elements that show each placed view.
    placements: HashMap<EntityId, Weak<ViewPlacement>>,
    /// Views whose last placement was dropped, released unless placed again.
    unplaced_views: NotifiedViews,
    /// Each nested render drains only its suffix, leaving the caller's reads in place.
    reads: RefCell<Vec<EntityId>>,
    recording: bool,
    /// The child views that read each entity in their last render, or are it.
    observers: HashMap<EntityId, HashSet<EntityId>>,
    /// What each child view read in its last render.
    view_reads: HashMap<EntityId, Vec<EntityId>>,
    /// The views [`Self::rows`] made.
    row_views: rows::RowViews,
    pub(crate) devtools: DevtoolsFlags,
    images: images::ImageAssets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RedrawSource {
    Explicit,
    ViewNotification,
    Element,
    PlatformLifecycle,
    PlatformResize,
    PlatformScaleFactor,
    PlatformFocus,
    PlatformInput,
    PlatformRedraw,
    AnimationFrame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RedrawSourceCounts {
    pub explicit: u64,
    pub view_notification: u64,
    pub element: u64,
    pub platform_lifecycle: u64,
    pub platform_resize: u64,
    pub platform_scale_factor: u64,
    pub platform_focus: u64,
    pub platform_input: u64,
    pub platform_redraw: u64,
    pub animation_frame: u64,
}

impl RedrawSourceCounts {
    fn increment(&mut self, source: RedrawSource) {
        match source {
            RedrawSource::Explicit => self.explicit += 1,
            RedrawSource::ViewNotification => self.view_notification += 1,
            RedrawSource::Element => self.element += 1,
            RedrawSource::PlatformLifecycle => self.platform_lifecycle += 1,
            RedrawSource::PlatformResize => self.platform_resize += 1,
            RedrawSource::PlatformScaleFactor => self.platform_scale_factor += 1,
            RedrawSource::PlatformFocus => self.platform_focus += 1,
            RedrawSource::PlatformInput => self.platform_input += 1,
            RedrawSource::PlatformRedraw => self.platform_redraw += 1,
            RedrawSource::AnimationFrame => self.animation_frame += 1,
        }
    }
}

/// What one window needs drawn, and the inputs its build reads.
pub(crate) struct WindowFrameState {
    pub(crate) pending_updates: HashSet<EntityId>,
    pub(crate) needs_rebuild: bool,
    pub(crate) dirty: bool,
    redraw_scheduler: RedrawScheduler,
    pub(crate) viewport_size: Size,
    pub(crate) runtime_view_notifier: Option<(EntityId, ViewNotifier)>,
    /// A rebuild of the whole tree was asked for, not just notified entities.
    pub(crate) explicit_rebuild: bool,
    /// Entities the last build of the root read.
    pub(crate) root_reads: HashSet<EntityId>,
    /// The window's focus after its last dispatch, and a change app code asked for.
    pub(crate) focused: Option<crate::core::ElementId>,
    pub(crate) focus_request: Option<focus::FocusRequest>,
}

impl WindowFrameState {
    pub(crate) fn new(viewport_size: Size) -> Self {
        Self {
            pending_updates: HashSet::new(),
            explicit_rebuild: true,
            root_reads: HashSet::new(),
            needs_rebuild: true,
            dirty: true,
            redraw_scheduler: RedrawScheduler::default(),
            viewport_size,
            runtime_view_notifier: None,
            focused: None,
            focus_request: None,
        }
    }

    pub(crate) fn mark_notified(&mut self, entity_id: EntityId) {
        self.pending_updates.insert(entity_id);
        self.needs_rebuild = true;
        self.mark_redraw(RedrawSource::ViewNotification);
    }

    pub(crate) fn request_rebuild(&mut self) {
        self.needs_rebuild = true;
        self.explicit_rebuild = true;
        self.mark_redraw(RedrawSource::Explicit);
    }

    pub(crate) fn mark_redraw(&mut self, source: RedrawSource) {
        self.dirty = true;
        self.redraw_scheduler.mark_redraw(source);
    }

    pub(crate) fn has_frame_work(&self) -> bool {
        self.dirty
            || self.focus_request.is_some()
            || self.needs_rebuild
            || !self.pending_updates.is_empty()
            || self
                .runtime_view_notifier
                .as_ref()
                .is_some_and(|(_, notifier)| notifier.is_notified())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct RedrawScheduler {
    counts: RedrawSourceCounts,
    platform_redraw_pending: bool,
}

impl RedrawScheduler {
    fn mark_redraw(&mut self, source: RedrawSource) {
        self.counts.increment(source);
    }

    fn request_platform_redraw(&mut self, source: RedrawSource) -> bool {
        self.mark_redraw(source);
        if self.platform_redraw_pending {
            return false;
        }
        self.platform_redraw_pending = true;
        true
    }

    fn complete_frame(&mut self) {
        self.platform_redraw_pending = false;
    }
}

impl AppContext {
    pub fn new() -> Self {
        let keymap = match Keymap::with_standard_bindings() {
            Ok(keymap) => keymap,
            Err(err) => panic!("failed to initialize standard keymap: {err}"),
        };

        Self {
            entities: EntityStore::new(),
            frame: WindowFrameState::new(Size::ZERO),
            windows: Windows::default(),
            running: false,
            keymap,
            clipboard: Rc::new(RefCell::new(MemoryClipboard::new())),
            menus: menus::MenuState::default(),
            path_prompts: Vec::new(),
            app_action_handlers: Vec::new(),
            update_queue: Arc::default(),
            effects: Effects::default(),
            foreground_tasks: ForegroundExecutor::default(),
            background: BackgroundExecutor::default(),
            foreground: ForegroundQueue::default(),
            animation_frames: AnimationFrameRequests::default(),
            timed_frames: HashMap::new(),
            frame_timing: FrameTiming::default(),
            child_views: HashMap::new(),
            notified_views: NotifiedViews::default(),
            placements: HashMap::new(),
            unplaced_views: NotifiedViews::default(),
            reads: RefCell::default(),
            recording: false,
            observers: HashMap::new(),
            view_reads: HashMap::new(),
            row_views: rows::RowViews::default(),
            devtools: DevtoolsFlags::from_env(),
            images: images::ImageAssets::default(),
        }
    }

    /// A `Send` handle that other threads use to update this application.
    pub fn app_handle(&self) -> AppHandle {
        AppHandle::new(&self.update_queue)
    }

    pub(crate) fn update_queue(&self) -> &Arc<AppUpdateQueue> {
        &self.update_queue
    }

    /// Apply updates sent through [`AppHandle`], in the order they were sent.
    pub(crate) fn apply_handle_updates(&mut self) {
        loop {
            let updates = self.update_queue.take();
            if updates.is_empty() {
                break;
            }
            for update in updates {
                update(self);
            }
        }
    }

    /// Create a new entity
    pub fn create<T: 'static>(&mut self, state: T) -> Entity<T> {
        let id = self.entities.insert(state);
        Entity::new(id)
    }

    /// Get an entity by ID. A view rendering now renders again when it is
    /// notified.
    pub fn get<T: 'static>(&self, entity: Entity<T>) -> Option<std::cell::Ref<'_, T>> {
        self.record_read(entity.id());
        self.entities.get::<T>(entity.id())
    }

    /// Get a mutable reference to an entity. Counts as a read, as [`Self::get`].
    pub fn get_mut<T: 'static>(&self, entity: Entity<T>) -> Option<std::cell::RefMut<'_, T>> {
        self.record_read(entity.id());
        self.entities.get_mut::<T>(entity.id())
    }

    fn record_read(&self, id: EntityId) {
        if self.recording {
            self.reads.borrow_mut().push(id);
        }
    }

    /// Run `render`, returning what it produced and the entities it read.
    pub(crate) fn recording_reads<R>(
        &mut self,
        render: impl FnOnce(&mut Self) -> R,
    ) -> (R, std::vec::Drain<'_, EntityId>) {
        let (result, start) = self.track_reads(render);
        (result, self.reads.get_mut().drain(start..))
    }

    fn track_reads<R>(&mut self, render: impl FnOnce(&mut Self) -> R) -> (R, usize) {
        let start = self.reads.get_mut().len();
        let nested = std::mem::replace(&mut self.recording, true);
        let result = render(self);
        self.recording = nested;
        (result, start)
    }

    /// Keep `view` to be placed in trees with [`crate::elements::view`]. It
    /// renders where it is placed, and again only when it or an entity its
    /// last render read is notified; the tree around it is not rebuilt then.
    ///
    /// The view lives until [`Self::release`] or until, after it was placed,
    /// no window's tree places it any more. It is then dropped with its state
    /// and queued listener updates, and placing it again panics.
    pub fn new_view<V: View>(&mut self, view: V) -> Entity<V> {
        let marker = self.create(());
        let entity = Entity::<V>::new(marker.id());
        let notifier = ViewNotifier::queued(entity.id(), self.notified_views.clone());
        self.child_views.insert(
            entity.id(),
            Box::new(RuntimeView::new(entity, notifier, view)),
        );
        self.observers
            .entry(entity.id())
            .or_default()
            .insert(entity.id());
        entity
    }

    /// Render the child view `id`, unless it was released before its turn.
    pub(crate) fn render_child_view(
        &mut self,
        id: EntityId,
    ) -> Option<crate::elements::AnyElement> {
        let mut view = self.child_views.remove(&id)?;
        let (element, start) = self.track_reads(|app| view.render_any(app));
        if !self.restore_child_view(id, view) {
            self.reads.get_mut().truncate(start);
            return Some(element);
        }
        // The previous dependencies must remain visible until the callback returns.
        let reads = self.view_reads.entry(id).or_default();
        for &old in reads.iter() {
            if old != id
                && let Some(views) = self.observers.get_mut(&old)
            {
                views.remove(&id);
            }
        }
        // Reuse steady rows without pinning each view's largest dependency list.
        let current = self.reads.get_mut().drain(start..);
        if reads.len() == current.len() {
            reads.copy_from_slice(current.as_slice());
        } else {
            *reads = current.collect();
        }
        for read in reads.iter() {
            self.observers.entry(*read).or_default().insert(id);
        }
        Some(element)
    }

    /// The child views that render again because `notified` changed, or
    /// `None` when the window's root has to be rebuilt for it: the root read
    /// it, or no child view did.
    pub(crate) fn views_notified_by(&self, notified: EntityId) -> Option<&HashSet<EntityId>> {
        if self.frame.root_reads.contains(&notified) {
            return None;
        }
        self.observers
            .get(&notified)
            .filter(|views| !views.is_empty())
    }

    /// The child views whose last render read `entity`, or that are it.
    pub(crate) fn views_reading(&self, entity: EntityId) -> Vec<EntityId> {
        self.observers
            .get(&entity)
            .map(|views| views.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Notify the child views whose listeners fired since the last frame.
    pub(crate) fn notify_queued_views(&mut self) {
        let notified = std::mem::take(&mut *self.notified_views.borrow_mut());
        for id in notified {
            // A released view's listeners can still fire from a tree that shows it.
            if self.child_views.contains_key(&id) {
                self.notify(id);
            }
        }
    }

    /// Mark an entity as needing re-render.
    ///
    /// A window's root view redraws only its own window; any other entity may be
    /// read by every window, so every window rebuilds.
    pub fn notify(&mut self, entity_id: EntityId) {
        self.effects.push_notify(entity_id);
        match self.windows.window_of_view(entity_id) {
            Some(window) => self.window_frame_mut(window).mark_notified(entity_id),
            None => self.for_each_window_frame(|frame| frame.mark_notified(entity_id)),
        }
    }

    /// Request a full rebuild of every window's UI tree
    pub fn request_rebuild(&mut self) {
        self.for_each_window_frame(WindowFrameState::request_rebuild);
    }

    /// Request a redraw of every window without rebuilding the UI tree
    pub fn request_redraw(&mut self) {
        self.for_each_window_frame(|frame| frame.mark_redraw(RedrawSource::Explicit));
    }

    /// Rebuild only the window whose frame runs now, such as after it resized.
    pub(crate) fn request_window_rebuild(&mut self) {
        self.frame.request_rebuild();
    }

    pub(crate) fn mark_redraw_from(&mut self, source: RedrawSource) {
        self.frame.mark_redraw(source);
    }

    pub(crate) fn request_platform_redraw_from(&mut self, source: RedrawSource) -> bool {
        self.frame.dirty = true;
        self.frame.redraw_scheduler.request_platform_redraw(source)
    }

    pub(crate) fn complete_redraw_frame(&mut self) {
        self.frame.redraw_scheduler.complete_frame();
        if !self.frame.needs_rebuild && self.frame.pending_updates.is_empty() {
            self.frame.dirty = false;
        }
    }

    pub(crate) fn preserve_frame_work(&mut self) {
        self.frame.dirty = true;
    }

    /// Whether anything is pending that a frame of the current window would render.
    ///
    /// The single definition of "idle" for the frame pipeline; runners must not
    /// re-derive it from the individual flags.
    pub fn has_frame_work(&self) -> bool {
        self.frame.has_frame_work() || !self.effects.is_empty()
    }

    /// Whether any open window has something to draw.
    pub fn any_window_has_frame_work(&self) -> bool {
        self.has_frame_work() || self.windows.any_inactive_frame_work()
    }

    pub fn redraw_source_counts(&self) -> RedrawSourceCounts {
        self.frame.redraw_scheduler.counts
    }

    pub fn platform_redraw_pending(&self) -> bool {
        self.frame.redraw_scheduler.platform_redraw_pending
    }

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    pub fn keymap_mut(&mut self) -> &mut Keymap {
        &mut self.keymap
    }

    pub fn add_action_handler(&mut self, handler: impl ActionHandler + 'static) {
        self.app_action_handlers.push(Box::new(handler));
    }

    pub(crate) fn dispatch_app_action(&mut self, action: &ActionId) -> ActionOutcome {
        for handler in &mut self.app_action_handlers {
            if action.requires_enabled() && !handler.action_handler_enabled() {
                continue;
            }

            let outcome = handler.run_action(action);
            if outcome.is_handled() {
                return outcome;
            }
        }

        ActionOutcome::Ignored
    }

    /// Drawable viewport size of the window being built or drawn.
    pub fn viewport_size(&self) -> Size {
        self.frame.viewport_size
    }

    pub(crate) fn set_viewport_size(&mut self, size: Size) {
        self.frame.viewport_size = size;
    }

    pub(crate) fn set_runtime_view_notifier(
        &mut self,
        entity_id: EntityId,
        notifier: ViewNotifier,
    ) {
        self.frame.runtime_view_notifier = Some((entity_id, notifier));
    }

    pub(crate) fn consume_runtime_view_notification(&mut self) -> bool {
        let Some((entity_id, notifier)) = &self.frame.runtime_view_notifier else {
            return false;
        };
        let entity_id = *entity_id;

        if !notifier.take_notified() {
            return false;
        }

        self.notify(entity_id);
        true
    }

    /// Check if the application is running
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Request the application to quit
    pub fn quit(&mut self) {
        self.running = false;
    }
}

impl Default for AppContext {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct RuntimeView<V: View> {
    entity: Entity<V>,
    notifier: ViewNotifier,
    updates: ViewUpdates<V>,
    view: V,
}

impl<V: View> RuntimeView<V> {
    pub(crate) fn new(entity: Entity<V>, notifier: ViewNotifier, view: V) -> Self {
        Self {
            entity,
            notifier,
            updates: ViewUpdates::new(),
            view,
        }
    }

    pub(crate) fn render(&mut self, app: &mut AppContext) -> V::Element {
        // The window owns its root even if a listener removes the entity marker.
        self.apply_updates(app, false);
        // So the next render already shows what observers derive from them.
        app.flush_effects();
        self.render_after_updates(app)
    }

    pub(super) fn render_after_updates(&mut self, app: &mut AppContext) -> V::Element {
        let mut view_cx = self.context(app);
        // Under `dx serve --hot-patch` this calls the latest patched `render`.
        #[cfg(feature = "hot-reload")]
        return subsecond::HotFn::current(V::render).call((&mut self.view, &mut view_cx));
        #[cfg(not(feature = "hot-reload"))]
        self.view.render(&mut view_cx)
    }

    /// Run the queued listener updates, in the order their events arrived.
    pub(crate) fn apply_updates(&mut self, app: &mut AppContext, is_child: bool) {
        // One may queue more.
        'updates: loop {
            let updates = self.updates.take();
            if updates.is_empty() {
                break;
            }
            for update in updates {
                let mut view_cx = self.context(app);
                update(&mut self.view, &mut view_cx);
                if is_child && !app.entities.contains(self.entity.id()) {
                    break 'updates;
                }
            }
        }
    }

    fn context<'a>(&self, app: &'a mut AppContext) -> ViewContext<'a, V> {
        ViewContext::with_parts(
            app,
            self.entity,
            self.notifier.clone(),
            self.updates.clone(),
        )
    }
}

/// Application builder and runner
pub struct App {
    context: AppContext,
}

impl App {
    pub fn new() -> Self {
        Self {
            context: AppContext::new(),
        }
    }

    /// Run the application with a root view builder
    #[cfg_attr(
        not(any(all(target_os = "macos", feature = "metal"), feature = "winit")),
        allow(unused_variables)
    )]
    pub fn run<F, E>(mut self, build_root: F)
    where
        F: FnMut(&mut AppContext) -> E + 'static,
        E: Element + 'static,
    {
        #[cfg(any(all(target_os = "macos", feature = "metal"), feature = "winit"))]
        {
            self.context.running = true;
            #[cfg(feature = "hot-reload")]
            hot_reload::connect(&self.context);

            // Create the main window
            let window_options = WindowOptions::default().title("RUI Application");
            let _window_id = open_main_window(&mut self.context, window_options.clone());

            // Start the platform-specific event loop
            crate::platform::run_native_app(self.context, build_root, window_options);
        }

        #[cfg(not(any(all(target_os = "macos", feature = "metal"), feature = "winit")))]
        {
            self.context.running = true;
            panic!("{}", unsupported_platform_error());
        }
    }

    /// Run the application with a long-lived stateful view.
    pub fn run_view<V>(self, view: V)
    where
        V: View,
        V::Element: Element + 'static,
    {
        let window_options = WindowOptions::default().title("RUI Application");
        self.run_view_with_options(window_options, view);
    }

    /// Run with custom window options
    #[cfg_attr(
        not(any(all(target_os = "macos", feature = "metal"), feature = "winit")),
        allow(unused_variables)
    )]
    pub fn run_with_options<F, E>(mut self, options: WindowOptions, build_root: F)
    where
        F: FnMut(&mut AppContext) -> E + 'static,
        E: Element + 'static,
    {
        #[cfg(any(all(target_os = "macos", feature = "metal"), feature = "winit"))]
        {
            self.context.running = true;
            #[cfg(feature = "hot-reload")]
            hot_reload::connect(&self.context);

            let _window_id = open_main_window(&mut self.context, options.clone());

            crate::platform::run_native_app(self.context, build_root, options);
        }

        #[cfg(not(any(all(target_os = "macos", feature = "metal"), feature = "winit")))]
        {
            self.context.running = true;
            panic!("{}", unsupported_platform_error());
        }
    }

    /// Run a long-lived stateful view with custom window options.
    #[cfg_attr(
        not(any(all(target_os = "macos", feature = "metal"), feature = "winit")),
        allow(unused_variables)
    )]
    pub fn run_view_with_options<V>(mut self, options: WindowOptions, view: V)
    where
        V: View,
        V::Element: Element + 'static,
    {
        #[cfg(any(all(target_os = "macos", feature = "metal"), feature = "winit"))]
        {
            self.context.running = true;
            #[cfg(feature = "hot-reload")]
            hot_reload::connect(&self.context);

            let window_id = open_main_window(&mut self.context, options.clone());
            let view_marker = self.context.create(());
            let view_entity = Entity::<V>::new(view_marker.id());
            let notifier = ViewNotifier::new();
            self.context
                .attach_root_view(window_id, view_entity.id(), notifier.clone());

            let mut runtime_view = RuntimeView::new(view_entity, notifier, view);

            crate::platform::run_native_app(
                self.context,
                move |context| runtime_view.render(context),
                options,
            );
        }

        #[cfg(not(any(all(target_os = "macos", feature = "metal"), feature = "winit")))]
        {
            self.context.running = true;
            panic!("{}", unsupported_platform_error());
        }
    }
}

#[cfg(any(all(target_os = "macos", feature = "metal"), feature = "winit"))]
fn open_main_window(context: &mut AppContext, options: WindowOptions) -> WindowId {
    context.register_window(options)
}

#[cfg(not(any(all(target_os = "macos", feature = "metal"), feature = "winit")))]
fn unsupported_platform_error() -> crate::platform::window::PlatformWindowError {
    crate::platform::window::PlatformWindowError::unsupported(
        std::env::consts::OS,
        crate::platform::window::PlatformWindowFeature::Lifecycle,
    )
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
