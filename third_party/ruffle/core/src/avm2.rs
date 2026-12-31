//! ActionScript Virtual Machine 2 (AS3) support

use crate::avm2::bytearray::ObjectEncoding;
use crate::avm2::class::{AllocatorFn, CustomConstructorFn};
use crate::avm2::e4x::XmlSettings;
use crate::avm2::error::{
    Error1014Type, make_error_1014, make_error_1027, make_error_1047, make_error_1107,
    make_error_2022, make_error_2023,
};
use crate::avm2::function::exec;
use crate::avm2::globals::{
    SystemClassDefs, SystemClasses, init_builtin_system_class_defs, init_builtin_system_classes,
    init_native_system_classes,
};
use crate::avm2::method::{Method, NativeMethodImpl};
use crate::avm2::object::FunctionObject;
use crate::avm2::scope::ScopeChain;
use crate::avm2::script::{Script, TranslationUnit};
use crate::avm2::stack::Stack;
use crate::character::Character;
use crate::context::UpdateContext;
use crate::display_object::{DisplayObject, MovieClip, TDisplayObject};
use crate::string::{AvmString, StringContext};
use crate::tag_utils::SwfMovie;
use crate::{PlayerMode, PlayerRuntime};

use fnv::FnvHashMap;
use gc_arena::lock::GcRefLock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_wstr::WStr;
use swf::DoAbc2Flag;
use swf::avm2::read::Reader;
use swf::error::AbcParseError;

#[macro_export]
macro_rules! avm_debug {
    ($avm: expr, $($arg:tt)*) => (
        if $avm.show_debug_output() {
            tracing::debug!($($arg)*)
        }
    )
}

pub mod activation;
pub mod wiiflash_m128_jit; // Mission 128 (E): experimental AVM2 -> PowerPC translator
mod amf;
pub mod api_version;
mod array;
pub mod bytearray;
mod call_stack;
mod class;
mod domain;
pub(crate) mod dynamic_map;
mod e4x;
pub mod error;
pub mod error_messages;
mod events;
mod filters;
mod flv;
mod function;
pub mod globals;
mod index;
pub(crate) mod m155_lean;
pub(crate) mod m155_native; // Mission 155 (D1)
mod metadata;
mod method;
mod multiname;
mod namespace;
pub mod object;
mod op;
mod optimizer;
mod parameters;
pub mod property;
mod property_map;
pub mod packed_value; // WiiFlash Mission 130 (B3)
#[cfg(feature = "wiiflash_split_slots")]
mod m156_slots; // WiiFlash Mission 156 (F1)
mod qname;
mod regexp;
mod scope;
pub mod script;
#[cfg(feature = "known_stubs")]
pub mod specification;
mod stack;
mod stubs;
mod traits;
mod value;
pub mod vector;
mod verify;
mod vtable;

pub use crate::avm2::activation::Activation;
pub use crate::avm2::array::ArrayStorage;
pub use crate::avm2::call_stack::CallStack;
pub use crate::avm2::class::Class;
#[allow(unused)] // For debug_ui
pub use crate::avm2::domain::{Domain, DomainPtr};
pub use crate::avm2::domain::{WIIFLASH_M116_LAZY_ABC, WIIFLASH_M116_LAZY_COUNTS, WIIFLASH_M117_CLASS_DOMAIN}; // WiiFlash Missions 116 (R3), 117 (C3)
pub use crate::avm2::error::Error;
pub use crate::avm2::flv::FlvValueAvm2Ext;
pub use crate::avm2::function::FunctionArgs;
pub use crate::avm2::globals::flash::ui::context_menu::make_context_menu_state;
pub use crate::avm2::multiname::Multiname;
pub use crate::avm2::namespace::{CommonNamespaces, Namespace};
pub use crate::avm2::object::{
    ArrayObject, BitmapDataObject, ClassObject, EventObject, LoaderInfoObject, Object,
    SharedObjectObject, SoundChannelObject, Stage3DObject, StageObject, TObject,
};
pub use crate::avm2::qname::QName;
pub use crate::avm2::value::Value;

use self::api_version::ApiVersion;
use self::object::WeakObject;
use self::scope::Scope;

const BROADCAST_WHITELIST: [&[u8]; 4] =
    [b"enterFrame", b"exitFrame", b"frameConstructed", b"render"];

/// The state of an AVM2 interpreter.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Avm2<'gc> {
    /// The Flash Player version we're emulating.
    player_version: u8,

    /// The player runtime we're emulating
    #[collect(require_static)]
    pub player_runtime: PlayerRuntime,

    /// Values currently present on the operand stack.
    stack: Stack<'gc>,

    /// Scopes currently present of the scope stack.
    scope_stack: Vec<Scope<'gc>>,

    /// The current call stack of the player.
    call_stack: GcRefLock<'gc, CallStack<'gc>>,

    /// This domain is used exclusively for classes from playerglobals
    playerglobals_domain: Domain<'gc>,

    /// The domain associated with 'stage.loaderInfo.applicationDomain'.
    /// Note that this is a parent of the root movie clip's domain
    /// (which can be observed from ActionScript)
    stage_domain: Domain<'gc>,

    /// System classes.
    system_classes: Option<SystemClasses<'gc>>,

    /// System class definitions.
    system_class_defs: Option<SystemClassDefs<'gc>>,

    /// Top-level global object. It contains most top-level types (Object, Class) and functions.
    /// However, it's not strictly defined which items end up there.
    toplevel_global_object: Option<Object<'gc>>,

    /// Pre-created known namespaces.
    namespaces: Gc<'gc, CommonNamespaces<'gc>>,

    #[collect(require_static)]
    native_method_table: &'static [Option<NativeMethodImpl>],

    #[collect(require_static)]
    native_instance_allocator_table: &'static [Option<AllocatorFn>],

    #[collect(require_static)]
    native_call_handler_table: &'static [Option<NativeMethodImpl>],

    #[collect(require_static)]
    native_custom_constructor_table: &'static [Option<CustomConstructorFn>],

    native_fast_call_list: &'static [usize],

    /// A list of objects which are capable of receiving broadcasts.
    ///
    /// Certain types of events are "broadcast events" that are emitted on all
    /// constructed objects in order of their creation, whether or not they are
    /// currently present on the display list. This list keeps track of that.
    broadcast_list: FnvHashMap<AvmString<'gc>, Vec<WeakObject<'gc>>>,

    /// WiiFlash Mission 155 (A1): which broadcast events ever got a listener (1 enterFrame, 2 frameConstructed,
    /// 4 exitFrame, 8 any other).
    m155_heard: u8,

    alias_to_class_map: FnvHashMap<AvmString<'gc>, ClassObject<'gc>>,
    class_to_alias_map: FnvHashMap<Class<'gc>, AvmString<'gc>>,

    #[collect(require_static)]
    pub xml_settings: XmlSettings,

    pub default_bytearray_encoding: ObjectEncoding,

    /// The api version of our root movie clip. Note - this is used as the
    /// api version for swfs loaded via `Loader`, overriding the api version
    /// specified in the loaded SWF. This is only used for API versioning (hiding
    /// definitions from playerglobals) - version-specific behavior in things like
    /// `gotoAndPlay` uses the current movie clip's SWF version.
    #[collect(require_static)]
    pub root_api_version: ApiVersion,

    #[cfg(feature = "avm_debug")]
    pub debug_output: bool,

    pub optimizer_enabled: bool,
}

/// Mission 91: an AVM2 class was needed while the built-ins were deferred. Every path that can create AVM2
/// objects for an AVM1 root movie calls `UpdateContext::m91_ensure_avm2` first, so this means a missed path:
/// stop with a clear message (the FATAL screen shows it) instead of misbehaving.
#[cold]
#[inline(never)]
fn m91_not_loaded() -> ! {
    panic!("SWFii M91: AVM2 built-in classes were needed before they were loaded (lazy AVM2 for an AVM1 movie). \
            Create sd:/wiiflash/m91-off.txt to load them at startup as in M90, and please report the game.")
}

impl<'gc> Avm2<'gc> {
    /// Construct a new AVM interpreter.
    pub fn new(
        context: &mut StringContext<'gc>,
        player_version: u8,
        player_runtime: PlayerRuntime,
    ) -> Self {
        let mc = context.gc();

        let playerglobals_domain = Domain::uninitialized_domain(mc, None);
        let stage_domain = Domain::uninitialized_domain(mc, Some(playerglobals_domain));

        let namespaces = CommonNamespaces::new(context);

        Self {
            player_version,
            player_runtime,
            stack: Stack::new(mc),
            scope_stack: Vec::new(),
            call_stack: GcRefLock::new(mc, CallStack::new().into()),
            playerglobals_domain,
            stage_domain,
            system_classes: None,
            system_class_defs: None,
            toplevel_global_object: None,

            namespaces: Gc::new(mc, namespaces),

            native_method_table: Default::default(),
            native_instance_allocator_table: Default::default(),
            native_call_handler_table: Default::default(),
            native_custom_constructor_table: Default::default(),
            native_fast_call_list: Default::default(),
            broadcast_list: Default::default(),
            m155_heard: 0,

            alias_to_class_map: Default::default(),
            class_to_alias_map: Default::default(),

            xml_settings: XmlSettings::new_default(),
            default_bytearray_encoding: ObjectEncoding::Amf3,

            // Set the lowest version for now - this will be overridden when we set our movie
            root_api_version: ApiVersion::AllVersions,

            #[cfg(feature = "avm_debug")]
            debug_output: false,

            optimizer_enabled: true,
        }
    }

    pub fn load_player_globals(context: &mut UpdateContext<'gc>) {
        debug_assert!(!context.avm2.is_ready(), "AVM2 built-ins loaded twice");
        let globals = context.avm2.playerglobals_domain;
        globals::load_playerglobal(context, globals);
    }

    pub fn playerglobals_domain(&self) -> Domain<'gc> {
        self.playerglobals_domain
    }

    /// Return the current set of system classes.
    ///
    /// This function panics if the interpreter has not yet been initialized.
    pub fn classes(&self) -> &SystemClasses<'gc> {
        match self.system_classes.as_ref() {
            Some(c) => c,
            None => m91_not_loaded(),
        }
    }

    /// Mission 91: whether the AVM2 built-in classes are loaded. While they are not (an AVM1 root movie with
    /// lazy loading, see `UpdateContext::m91_ensure_avm2`), no AVM2 object can exist.
    #[inline]
    pub fn is_ready(&self) -> bool {
        self.system_classes.is_some()
    }

    /// Return the current set of system class definitions.
    ///
    /// This function panics if the interpreter has not yet been initialized.
    pub fn class_defs(&self) -> &SystemClassDefs<'gc> {
        match self.system_class_defs.as_ref() {
            Some(c) => c,
            None => m91_not_loaded(),
        }
    }

    pub fn toplevel_global_object(&self) -> Option<Object<'gc>> {
        self.toplevel_global_object
    }

    pub fn register_class_alias(&mut self, name: AvmString<'gc>, class_object: ClassObject<'gc>) {
        self.alias_to_class_map.insert(name, class_object);
        self.class_to_alias_map
            .insert(class_object.inner_class_definition(), name);
    }

    pub fn get_class_by_alias(&self, name: AvmString<'gc>) -> Option<ClassObject<'gc>> {
        self.alias_to_class_map.get(&name).copied()
    }

    pub fn get_alias_by_class(&self, cls: Class<'gc>) -> Option<AvmString<'gc>> {
        self.class_to_alias_map.get(&cls).copied()
    }

    /// Run a script's initializer method.
    #[inline(never)]
    pub fn run_script_initializer(
        script: Script<'gc>,
        context: &mut UpdateContext<'gc>,
    ) -> Result<(), Error<'gc>> {
        let (method, global_object, domain) = script.init();

        let scope = ScopeChain::new(domain);
        // Script `global` classes extend Object
        let bound_superclass = Some(context.avm2.classes().object);

        // Provide a callee object if necessary
        let callee = if method.needs_arguments_object() {
            Some(FunctionObject::from_method(
                context,
                method,
                scope,
                Some(global_object.into()),
                bound_superclass,
            ))
        } else {
            None
        };

        // TODO can we skip creating this temporary Activation?
        let mut activation = Activation::from_nothing(context);

        exec(
            method,
            scope,
            global_object.into(),
            bound_superclass,
            FunctionArgs::empty(),
            &mut activation,
            callee,
        )?;

        Ok(())
    }

    /// Dispatch an event on an object.
    ///
    /// This will become its own self-contained activation and swallow
    /// any resulting error (after logging).
    ///
    /// Attempts to dispatch a non-event object will panic.
    ///
    /// Returns `true` if the event has been handled.
    pub fn dispatch_event(
        context: &mut UpdateContext<'gc>,
        event: EventObject<'gc>,
        target: Object<'gc>,
    ) -> bool {
        Self::dispatch_event_internal(context, event, target, false)
    }

    /// Simulate dispatching an event.
    ///
    /// This method is similar to [`Self::dispatch_event`],
    /// but it does not execute event handlers.
    ///
    /// Returns `true` when the event would have been handled if not simulated.
    pub fn simulate_event_dispatch(
        context: &mut UpdateContext<'gc>,
        event: EventObject<'gc>,
        target: Object<'gc>,
    ) -> bool {
        Self::dispatch_event_internal(context, event, target, true)
    }

    fn dispatch_event_internal(
        context: &mut UpdateContext<'gc>,
        event: EventObject<'gc>,
        target: Object<'gc>,
        simulate_dispatch: bool,
    ) -> bool {
        let mut activation = Activation::from_nothing(context);

        events::dispatch_event(&mut activation, target, event, simulate_dispatch)
    }

    /// Add an object to the broadcast list.
    ///
    /// Each broadcastable event contains its own broadcast list. You must
    /// register all objects that have event handlers with that event's
    /// broadcast list by calling this function. Attempting to register a
    /// broadcast listener for a non-broadcast event will do nothing.
    ///
    /// Attempts to register the same listener for the same event will also do
    /// nothing.
    /// WiiFlash Mission 155 (A1): no object ever listened to this broadcast event (bit of `m155_heard`), so creating
    /// and broadcasting it would do nothing.
    pub fn m155_no_listener(&self, bit: u8) -> bool {
        let none = self.m155_heard & bit == 0 && crate::wiiflash_m155::quiet_events();
        if none {
            crate::wiiflash_m155::EVENTS_SAVED.add(1);
        }
        none
    }

    pub fn register_broadcast_listener(
        context: &mut UpdateContext<'gc>,
        object: Object<'gc>,
        event_name: AvmString<'gc>,
    ) {
        if !BROADCAST_WHITELIST.iter().any(|x| *x == &event_name) {
            return;
        }

        // Mission 155 (A1)
        context.avm2.m155_heard |= if &event_name == b"enterFrame" {
            1
        } else if &event_name == b"frameConstructed" {
            2
        } else if &event_name == b"exitFrame" {
            4
        } else {
            8
        };
        let bucket = context.avm2.broadcast_list.entry(event_name).or_default();

        for entry in bucket.iter() {
            // Note: comparing pointers is correct because GcWeak keeps its allocation alive,
            // so the pointers can't overlap by accident.
            if std::ptr::eq(entry.as_ptr(), object.as_ptr()) {
                return;
            }
        }

        bucket.push(object.downgrade());
    }

    /// Dispatch an event on all objects in the current execution list.
    ///
    /// `on_type` specifies a class or interface constructor whose instances,
    /// implementers, and/or subclasses define the set of objects that will
    /// receive the event. You can broadcast to just display objects, or
    /// specific interfaces, and so on.
    ///
    /// Attempts to broadcast a non-broadcast event will do nothing. To add a
    /// new broadcast type, you must add it to the `BROADCAST_WHITELIST` first.
    ///
    /// Attempts to broadcast a non-event object will panic.
    pub fn broadcast_event(
        context: &mut UpdateContext<'gc>,
        event: EventObject<'gc>,
        on_type: ClassObject<'gc>,
    ) {
        let event_name = event.event().event_type();

        if !BROADCAST_WHITELIST.iter().any(|x| *x == &event_name) {
            return;
        }

        let el_length = context
            .avm2
            .broadcast_list
            .entry(event_name)
            .or_default()
            .len();

        for i in 0..el_length {
            let object = context
                .avm2
                .broadcast_list
                .get(&event_name)
                .unwrap()
                .get(i)
                .copied();

            if let Some(object) = object.and_then(|obj| obj.upgrade(context.gc()))
                && object.is_of_type(on_type.inner_class_definition())
            {
                let mut activation = Activation::from_nothing(context);

                events::broadcast_event(&mut activation, object, event);
            }
        }
        // Once we're done iterating, remove dead weak references from the list.
        context
            .avm2
            .broadcast_list
            .entry(event_name)
            .or_default()
            .retain(|x| x.upgrade(context.gc_context).is_some());
    }

    pub fn lookup_class_for_character(
        activation: &mut Activation<'_, 'gc>,
        movie_clip: MovieClip<'gc>,
        domain: Domain<'gc>,
        name: AvmString<'gc>,
        id: u16,
    ) -> Result<ClassObject<'gc>, Error<'gc>> {
        let movie = movie_clip.movie();

        let class_object = domain
            .get_defined_value_handling_vector(activation, name)?
            .as_object()
            .and_then(|o| o.as_class_object())
            .ok_or_else(|| make_error_1014(activation, Error1014Type::ReferenceError, name))?;

        let class = class_object.inner_class_definition();

        let library = activation.context.library.library_for_movie_mut(movie);
        let character = library.character_by_id(id);

        if let Some(character) = character {
            if matches!(
                character,
                Character::EditText(_)
                    | Character::Graphic(_)
                    | Character::MovieClip(_)
                    | Character::Avm2Button(_)
            ) {
                // The class must extend DisplayObject to ensure that events
                // can properly be dispatched to them
                if !class.has_class_in_chain(activation.avm2().class_defs().display_object) {
                    return Err(make_error_2022(activation, class));
                }
            }
        } else if movie_clip.avm2_class().is_none() {
            // If this ID doesn't correspond to any character, and the MC that
            // we're processing doesn't have an AVM2 class set, then this
            // ClassObject is going to be the class of the MC. Ensure it
            // subclasses Sprite.
            if !class.has_class_in_chain(activation.avm2().class_defs().sprite) {
                return Err(make_error_2023(activation, class));
            }
        }

        Ok(class_object)
    }

    /// Load an ABC file embedded in a `DoAbc` or `DoAbc2` tag.
    pub fn do_abc(
        context: &mut UpdateContext<'gc>,
        data: &[u8],
        name: Option<AvmString<'gc>>,
        flags: DoAbc2Flag,
        domain: Domain<'gc>,
        movie: SwfMovie<'gc>,
    ) -> Result<Option<Script<'gc>>, Error<'gc>> {
        let _memtag = crate::memtag::scope(crate::memtag::ABC);
        let abc_at = crate::wiiflash_m120::abc_in_movie(data, movie);
        // WiiFlash Mission 156 (E1): a program kept compressed is unpacked whole for this one reading
        let mut m156_whole: Vec<u8> = Vec::new();
        let data = if swf::wiiflash_pack::abc::is_packed(data) {
            let mut w = swf::wiiflash_pack::abc::whole(data, &[]);
            if w.is_none() {
                context.renderer.wiiflash_reclaim(swf::wiiflash_pack::abc::MAX);
                w = swf::wiiflash_pack::abc::whole(data, &[]);
            }
            let Some(w) = w else {
                let n = movie.url().to_string();
                crate::loader::wiiflash_m147_load::note_abc_failure(&n, data.len());
                let mut activation = Activation::from_nothing(context);
                return Err(make_error_1107(&mut activation));
            };
            m156_whole = w;
            &m156_whole[..]
        } else {
            data
        };
        let mut reader = if abc_at.is_some() { Reader::new_wiiflash_ranges(data) } else { Reader::new(data) };
        let _parse_tag = crate::memtag::scope(crate::memtag::ABC_PARSE); // Mission 115: parse vs translation (PC memprof)
        let abc = reader.read();
        drop(_parse_tag);
        let abc = match abc {
            Ok(abc) => abc,
            Err(AbcParseError::MethodInfoOutOfBounds {
                method_count,
                method_index,
            }) => {
                let mut activation = Activation::from_nothing(context);
                return Err(make_error_1027(&mut activation, method_index, method_count));
            }
            // WiiFlash Mission 149 (E3): out of memory is not invalid bytecode: a controlled failure, told to the player
            // (on-screen notice, as a movie that cannot be loaded); the script raises the same VerifyError as before
            Err(AbcParseError::OutOfMemory { bytes }) => {
                let n = movie.url().to_string();
                crate::loader::wiiflash_m147_load::note_abc_failure(&n, bytes);
                let mut activation = Activation::from_nothing(context);
                return Err(make_error_1107(&mut activation));
            }
            Err(_) => {
                let mut activation = Activation::from_nothing(context);
                return Err(make_error_1107(&mut activation));
            }
        };

        drop(std::mem::take(&mut m156_whole)); // its parts are taken from the movie's packed data from now on

        let mut activation = Activation::from_domain(context, domain);
        // Make sure we have the correct domain for code that tries to access it
        // using `activation.domain()`
        activation.set_outer(ScopeChain::new(domain));

        if abc.scripts.is_empty() {
            return Err(make_error_1047(&mut activation));
        }

        let num_scripts = abc.scripts.len();
        let tunit = TranslationUnit::from_abc(abc, domain, name, movie, abc_at, activation.gc());
        // WiiFlash Mission 116 (R3): game ABCs register their class and definition names only; a class or script is
        // built when a lookup first needs it (avm2/domain.rs WIIFLASH_M116_LAZY_ABC). The script to run now (not
        // LAZY_INITIALIZE) is loaded here as before. Off = every class and script loaded now (Ruffle's eager path).
        if crate::avm2::domain::WIIFLASH_M116_LAZY_ABC.load(std::sync::atomic::Ordering::Relaxed)
            && !domain.is_playerglobals_domain(activation.avm2())
        {
            let abc = tunit.abc();
            #[cfg(not(target_os = "rvl-ios"))]
            if std::env::var_os("WIIFLASH_M117_ABCDBG").is_some() {
                eprintln!("M117DBG DoABC {:?} into domain {:p} (parent {:?}): {} classes, {} scripts, lazy flag {}",
                    name, domain.m117_ptr(), domain.parent_domain().map(|p| p.m117_ptr()), abc.instances.len(), num_scripts,
                    flags.contains(DoAbc2Flag::LAZY_INITIALIZE));
            }
            for (i, instance) in abc.instances.iter().enumerate() {
                let qname = QName::from_abc_multiname(&mut activation, tunit, instance.name)?;
                domain.add_pending_class(qname, tunit, i as u32, activation.gc());
            }
            for (i, script) in abc.scripts.iter().enumerate() {
                for t in script.traits.iter() {
                    let qname = QName::from_abc_multiname(&mut activation, tunit, t.name)?;
                    domain.add_pending_def(qname, tunit, i as u32, activation.gc());
                }
            }
            if !flags.contains(DoAbc2Flag::LAZY_INITIALIZE) {
                return Ok(Some(tunit.load_script(num_scripts as u32 - 1, &mut activation)?));
            }
            return Ok(None);
        }
        tunit.load_classes(&mut activation)?;
        for i in 0..num_scripts {
            tunit.load_script(i as u32, &mut activation)?;
        }

        if !flags.contains(DoAbc2Flag::LAZY_INITIALIZE) {
            return Ok(Some(tunit.get_script(num_scripts - 1).unwrap()));
        }
        Ok(None)
    }

    /// Load the playerglobal ABC file.
    pub fn load_builtin_abc(
        context: &mut UpdateContext<'gc>,
        data: &[u8],
        domain: Domain<'gc>,
        movie: SwfMovie<'gc>,
    ) {
        let abc_at = crate::wiiflash_m120::abc_in_movie(data, movie);
        let mut reader = if abc_at.is_some() { Reader::new_wiiflash_ranges(data) } else { Reader::new(data) };
        let abc = {
            let _t = crate::memtag::scope(crate::memtag::AVM2G_PARSE);
            match reader.read() {
                Ok(abc) => abc,
                Err(_) => panic!("Builtin ABC should be valid"),
            }
        };
        let _t = crate::memtag::scope(crate::memtag::AVM2G_TUNIT);

        let mut activation = Activation::from_domain(context, domain);
        // Make sure we have the correct domain for code that tries to access its
        // domain using `activation.domain()`
        activation.set_outer(ScopeChain::new(domain));

        let tunit = TranslationUnit::from_abc(abc, domain, None, movie, abc_at, activation.gc());

        globals::init_early_classes(&mut activation, tunit).expect("Early classes should load");

        // At this point we have everything necessary to load scripts and classes.

        let _t = crate::memtag::scope(crate::memtag::AVM2G_CLASSES);
        tunit
            .load_classes(&mut activation)
            .expect("Classes should load");
        let _t = crate::memtag::scope(crate::memtag::AVM2G_SYSDEFS);

        // These Classes are absolutely critical to the runtime, so make sure
        // we've registered them before anything else.
        init_builtin_system_class_defs(&mut activation);

        // The second script (script #1) is Toplevel.as, and includes important
        // builtin classes such as Namespace, QName, and XML.
        let _t = crate::memtag::scope(crate::memtag::AVM2G_TOPLEVEL);
        let toplevel_script = tunit
            .load_script(1, &mut activation)
            .expect("Script should load");

        // We intentionally avoid running the script initializer here
        let (_, toplevel_global, _) = toplevel_script.init();

        activation.avm2().toplevel_global_object = Some(toplevel_global);

        // HACK: Replace ScopeChains on the class vtable of `Object` to include
        // the toplevel global.
        let mc = activation.gc();

        let new_scope = ScopeChain::new(tunit.domain());
        let new_scope = new_scope.chain(mc, &[Scope::new(toplevel_global.into())]);

        activation
            .avm2()
            .classes()
            .object
            .vtable()
            .replace_scopes_with(mc, new_scope);

        // The scopes must be correct before we run the script initializer from
        // `init_builtin_system_classes`.
        init_builtin_system_classes(&mut activation);

        // The first script (script #0) is globals.as, and includes other builtin
        // classes that are less critical for the AVM to load.
        let _t = crate::memtag::scope(crate::memtag::AVM2G_GLOBALS);
        tunit
            .load_script(0, &mut activation)
            .expect("Script should load");
        init_native_system_classes(&mut activation);
    }

    pub fn stage_domain(&self) -> Domain<'gc> {
        self.stage_domain
    }

    /// Pushes an executable on the call stack
    pub fn push_call(&self, mc: &Mutation<'gc>, method: Method<'gc>) {
        self.call_stack.borrow_mut(mc).push(method)
    }

    /// Pops an executable off the call stack
    pub fn pop_call(&self, mc: &Mutation<'gc>) {
        self.call_stack.borrow_mut(mc).pop();
    }

    pub fn call_stack(&self) -> GcRefLock<'gc, CallStack<'gc>> {
        self.call_stack
    }

    pub fn capture_call_stack(&self) -> CallStack<'gc> {
        self.call_stack.borrow().capture()
    }

    fn push_scope(&mut self, scope: Scope<'gc>) {
        self.scope_stack.push(scope);
    }

    fn pop_scope(&mut self) {
        self.scope_stack.pop();
    }

    #[cfg(feature = "avm_debug")]
    #[inline]
    pub fn show_debug_output(&self) -> bool {
        self.debug_output
    }

    #[cfg(not(feature = "avm_debug"))]
    pub const fn show_debug_output(&self) -> bool {
        false
    }

    #[cfg(feature = "avm_debug")]
    pub fn set_show_debug_output(&mut self, visible: bool) {
        self.debug_output = visible;
    }

    #[cfg(not(feature = "avm_debug"))]
    pub const fn set_show_debug_output(&self, _visible: bool) {}

    /// Gets the public namespace, versioned based on the current root SWF.
    /// See `AvmCore::findPublicNamespace()`
    /// https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/AvmCore.cpp#L5809C25-L5809C25
    pub fn find_public_namespace(&self) -> Namespace<'gc> {
        self.namespaces.public_for(self.root_api_version)
    }

    pub fn optimizer_enabled(&self) -> bool {
        self.optimizer_enabled
    }

    pub fn set_optimizer_enabled(&mut self, value: bool) {
        self.optimizer_enabled = value;
    }

    // Report an uncaught AVM2 error.
    // TODO should the `display_object` parameter be optional or not?
    #[cold]
    #[inline(never)]
    pub fn uncaught_error(
        activation: &mut Activation<'_, 'gc>,
        _display_object: Option<DisplayObject<'gc>>,
        error: Error<'gc>,
        extra_info: &str,
    ) {
        // Flash Player traces uncaught errors, but when trace is disabled
        // (e.g. release mode), FP doesn't stringify the error for the second
        // time, which is observable.
        if activation.context.player_mode == PlayerMode::Debug {
            let stringified = error.to_string(activation);
            activation.context.avm_trace(&stringified);
        }

        // This will print the properly formatted error
        let stringified = error.to_string(activation);
        tracing::error!("{}: {}", extra_info, stringified);

        // TODO: push the error onto `loaderInfo.uncaughtErrorEvents`
    }
}

pub trait Avm2StrRepresentable: Sized {
    fn from_avm2_str(s: &WStr) -> Option<Self>;

    fn as_avm2_str<'gc>(
        &self,
        context: &impl crate::string::HasStringContext<'gc>,
    ) -> AvmString<'gc>;
}

/// WiiFlash Mission 131: bytes of one method's GC data (see `crate::wiiflash_m129::m131_method_size`).
pub(crate) fn wiiflash_m131_method_size() -> usize {
    method::Method::m131_data_size()
}
