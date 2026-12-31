//! Whole script representation

use super::api_version::ApiVersion;
use crate::PlayerRuntime;
use crate::avm2::activation::Activation;
use crate::avm2::class::Class;
use crate::avm2::domain::Domain;
use crate::avm2::error::{Error, make_error_1032};
use crate::avm2::globals::global_scope;
use crate::avm2::method::{Method, MethodAssociation};
use crate::avm2::object::{Object, ScriptObject, TObject};
use crate::avm2::scope::ScopeChain;
use crate::avm2::traits::{Trait, TraitKind};
use crate::avm2::vtable::VTable;
use crate::avm2::{Avm2, Multiname, Namespace};
use crate::context::UpdateContext;
use crate::string::{AvmAtom, AvmString};
use crate::tag_utils::SwfMovie;
use gc_arena::barrier::field;
use gc_arena::lock::OnceLock;
use gc_arena::{Collect, Gc, Mutation};
use std::cell::Cell;
use std::fmt::Debug;
use std::rc::Rc;
use swf::avm2::types::{
    AbcFile, Index, Method as AbcMethod, Multiname as AbcMultiname, Namespace as AbcNamespace,
    Script as AbcScript,
};

#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct TranslationUnit<'gc>(Gc<'gc, TranslationUnitData<'gc>>);

/// A loaded ABC file, with any loaded ABC items alongside it.
///
/// A `TranslationUnit` is constructed when ABC loading begins, and it stores
/// all loaded ABC items (classes, methods, and scripts) as they are loaded.
/// Unit items are loaded lazily and retained in the `TranslationUnit` for
/// later retrieval.
///
/// Loaded versions of ABC items consist of the types `Class`, `Method`, and
/// `Script`, all of which correspond to their `swf` equivalents, but with
/// names preloaded. This roughly corresponds to the logical "loading" phase of
/// ABC execution as documented in the AVM2 Overview. "Linking" takes place by
/// constructing the appropriate runtime object for that item.
#[derive(Clone, Collect)]
#[collect(no_drop)]
struct TranslationUnitData<'gc> {
    /// The domain that all scripts in the translation unit export defs to.
    domain: Domain<'gc>,

    /// The name from the original `DoAbc2` tag, or `None` if this came from a `DoAbc` tag
    name: Option<AvmString<'gc>>,

    /// The ABC file that all of the following loaded data comes from.
    #[collect(require_static)]
    abc: Rc<AbcFile>,

    /// All classes loaded from the ABC's class list.
    classes: Box<[OnceLock<Class<'gc>>]>,

    /// All methods loaded from the ABC's method list.
    methods: Box<[OnceLock<Method<'gc>>]>,

    /// All scripts loaded from the ABC's scripts list.
    scripts: Box<[OnceLock<Script<'gc>>]>,

    /// All strings loaded from the ABC's strings list.
    /// They're lazy loaded and offset by 1, with the 0th element being always the empty string.
    strings: Box<[OnceLock<AvmAtom<'gc>>]>,

    /// All namespaces loaded from the ABC's scripts list.
    namespaces: Box<[OnceLock<Namespace<'gc>>]>,

    /// All multinames loaded from the ABC's multiname list
    /// Note that some of these may have a runtime (lazy) component.
    /// Make sure to check for that before using them.
    multinames: Box<[OnceLock<Gc<'gc, Multiname<'gc>>>]>,

    /// The movie that this TranslationUnit was loaded from.
    movie: SwfMovie<'gc>,

    /// WiiFlash Mission 120 (A2): offset of the ABC data in `movie`'s data when method bodies keep only the place of
    /// their bytecode (u32::MAX = the AbcFile holds copies).
    wiiflash_abc_at: u32,
    /// WiiFlash Mission 149 (A): the block of the movie data holding it (u32::MAX = the body/core, else a segment).
    wiiflash_abc_block: u32,
    /// WiiFlash Mission 156 (E1): unpacked parts of a program kept compressed (`swf::wiiflash_pack::abc`).
    #[collect(require_static)]
    m156_unpacked: std::cell::RefCell<swf::wiiflash_pack::abc::Cache>,
}

impl<'gc> TranslationUnit<'gc> {
    /// Construct a new `TranslationUnit` for a given ABC file intended to
    /// execute within a particular domain.
    pub fn from_abc(
        abc: AbcFile,
        domain: Domain<'gc>,
        name: Option<AvmString<'gc>>,
        movie: SwfMovie<'gc>,
        wiiflash_abc_at: Option<(u32, u32)>,
        mc: &Mutation<'gc>,
    ) -> Self {
        use std::iter::repeat_n;
        let this = TranslationUnitData {
            domain,
            name,
            classes: repeat_n(OnceLock::new(), abc.classes.len()).collect(),
            methods: repeat_n(OnceLock::new(), abc.methods.len()).collect(),
            scripts: repeat_n(OnceLock::new(), abc.scripts.len()).collect(),
            strings: repeat_n(OnceLock::new(), abc.constant_pool.strings.len() + 1).collect(),
            namespaces: repeat_n(OnceLock::new(), abc.constant_pool.namespaces.len() + 1).collect(),
            multinames: repeat_n(OnceLock::new(), abc.constant_pool.multinames.len() + 1).collect(),
            movie,
            wiiflash_abc_at: wiiflash_abc_at.map(|a| a.1).unwrap_or(u32::MAX),
            wiiflash_abc_block: wiiflash_abc_at.map(|a| a.0).unwrap_or(u32::MAX),
            abc: Rc::new(abc),
            m156_unpacked: Default::default(),
        };

        Self(Gc::new(mc, this))
    }

    pub fn load_classes(self, activation: &mut Activation<'_, 'gc>) -> Result<(), Error<'gc>> {
        // Classes must be loaded in the order they appear in the constant pool,
        // to ensure that superclasses are loaded before subclasses

        let num_classes = self.0.classes.len();
        for i in 0..num_classes {
            let class = self.load_class(i as u32, activation)?;

            // NOTE: There are subtle differences between how a class is initially exported (here),
            // and how it's exported again when it is encountered in a trait (see `Script::load_traits`).
            // We currently don't handle them and just export it in the domain in both cases.
            self.domain()
                .export_class(class.name(), class, activation.gc());
        }

        Ok(())
    }

    /// Manually set a loaded class in this TranslationUnit. This is useful for
    /// early class setup.
    pub fn set_class(self, mc: &Mutation<'gc>, index: usize, class: Class<'gc>) {
        let classes = field!(Gc::write(mc, self.0), TranslationUnitData, classes).as_deref();
        classes[index].unlock().set(class).unwrap();
    }

    pub fn domain(self) -> Domain<'gc> {
        self.0.domain
    }

    // Retrieve the name associated with the original `DoAbc2` tag
    pub fn name(self) -> Option<AvmString<'gc>> {
        self.0.name
    }

    /// Retrieve the underlying `AbcFile` for this translation unit.
    pub fn abc(self) -> Rc<AbcFile> {
        self.0.abc.clone()
    }

    /// WiiFlash Mission 156 (E1): the same without a new handle.
    #[inline]
    pub fn abc_ref(self) -> &'gc AbcFile {
        &Gc::as_ref(self.0).abc
    }

    /// Determines whether this `TranslationUnit` and the provided
    /// `TranslationUnit` come from the same `AbcFile`.
    pub fn same_abc(self, other: TranslationUnit<'gc>) -> bool {
        Rc::ptr_eq(&self.0.abc, &other.0.abc)
    }

    pub fn movie(self) -> SwfMovie<'gc> {
        self.0.movie
    }

    /// WiiFlash Mission 120 (A2): the bytecode of an ABC method body of this unit. None = no memory to unpack it (M156).
    pub fn wiiflash_code<'a>(self, body: &'a swf::avm2::types::MethodBody) -> Option<std::borrow::Cow<'a, [u8]>>
    where
        'gc: 'a,
    {
        if self.0.wiiflash_abc_at == u32::MAX || body.code_len as usize == body.code.len() {
            return Some((&body.code[..]).into());
        }
        let at = self.0.wiiflash_abc_at as usize + body.code_at as usize;
        let block = self.0.movie.wiiflash_block_data(self.0.wiiflash_abc_block);
        if let Some(d) = block.get(self.0.wiiflash_abc_at as usize..).filter(|d| swf::wiiflash_pack::abc::is_packed(d)) {
            return self.0.m156_unpacked.borrow_mut().read(d, body.code_at as usize, body.code_len as usize).map(Into::into);
        }
        Some(block.get(at..at + body.code_len as usize).unwrap_or(&[]).into())
    }

    pub fn api_version(self, avm2: &Avm2<'gc>) -> ApiVersion {
        if self.domain().is_playerglobals_domain(avm2) {
            // FIXME: get this from the player version we're emulating
            match avm2.player_runtime {
                PlayerRuntime::FlashPlayer => ApiVersion::SWF_31,
                PlayerRuntime::AIR => ApiVersion::AIR_20_0,
            }
        } else {
            avm2.root_api_version
        }
    }

    /// Load a method from the ABC file and return its method definition.
    pub fn load_method(
        self,
        method_index: Index<AbcMethod>,
        is_function: bool,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Method<'gc>, Error<'gc>> {
        let idx = method_index.0 as usize;
        if let Some(method) = self.0.methods.get(idx).and_then(|m| m.get()) {
            return Ok(*method);
        }

        let write = Gc::write(activation.gc(), self.0);
        let methods = field!(write, TranslationUnitData, methods).as_deref();
        let method = Method::from_method_index(self, method_index, is_function, activation)?;
        methods[idx].unlock().set(method).unwrap();
        Ok(method)
    }

    /// Load a class from the ABC file and return its class definition.
    pub fn load_class(
        self,
        class_index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Class<'gc>, Error<'gc>> {
        let idx = class_index as usize;
        if let Some(class) = self.0.classes.get(idx).and_then(|c| c.get()) {
            return Ok(*class);
        }
        // WiiFlash Mission 117 (C3): a class is built in its own unit's domain, as Ruffle's eager DoABC load does. With
        // Mission 116's lazy ABC a class is built when first looked up, possibly from code of another domain (e.g. a
        // movie loaded with Loader.loadBytes into a child domain, whose classes were then resolved in the loader's
        // domain: superclass "not found", #1014/#1108). Switch: m117-abcdomain-off.txt (WIIFLASH_M117_ABCDOMAIN_OFF).
        if crate::avm2::domain::WIIFLASH_M117_CLASS_DOMAIN.load(std::sync::atomic::Ordering::Relaxed)
            && activation.domain().m117_ptr() != self.domain().m117_ptr()
        {
            let mut own = Activation::from_domain(activation.context, self.domain());
            own.set_outer(ScopeChain::new(self.domain()));
            return self.m117_build_class(class_index, &mut own);
        }
        self.m117_build_class(class_index, activation)
    }

    /// The body of `load_class` (Ruffle's code, unchanged): builds class `class_index` with `activation`.
    fn m117_build_class(
        self,
        class_index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Class<'gc>, Error<'gc>> {
        let idx = class_index as usize;
        if let Some(class) = self.0.classes.get(idx).and_then(|c| c.get()) {
            return Ok(*class);
        }
        let write = Gc::write(activation.gc(), self.0);
        let classes = field!(write, TranslationUnitData, classes).as_deref();
        let class = Class::from_abc_index(self, class_index, activation)?;
        classes[idx].unlock().set(class).unwrap();

        class.load_traits(activation, self, class_index)?;

        let c_class = class
            .c_class()
            .expect("Class::from_abc_index returns an i_class");

        class.validate_class(activation, false)?;
        c_class.validate_class(activation, false)?;

        class.init_vtable(activation)?;
        c_class.init_vtable(activation)?;

        Ok(class)
    }

    /// Load a script from the ABC file and return its script definition.
    pub fn load_script(
        self,
        script_index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Script<'gc>, Error<'gc>> {
        let idx = script_index as usize;
        if let Some(scripts) = self.0.scripts.get(idx).and_then(|s| s.get()) {
            return Ok(*scripts);
        }

        let write = Gc::write(activation.gc(), self.0);
        let scripts = field!(write, TranslationUnitData, scripts).as_deref();
        let script = Script::from_abc_index(self, script_index, self.0.domain, activation)?;
        scripts[idx].unlock().set(script).unwrap();
        // Export script traits in domain now that the Script is created (WiiFlash Mission 116: after it is stored, so
        // the domain can tell the owner of a pending name; nothing runs in between, so the order is unchanged)
        for trait_ in script.global_class().traits() {
            self.0.domain.export_definition(trait_.name(), script, activation.gc());
        }
        Ok(script)
    }

    /// WiiFlash Mission 116 (R3): class `index` if it is loaded already (no loading).
    pub fn loaded_class(self, index: usize) -> Option<Class<'gc>> {
        self.0.classes.get(index).and_then(|c| c.get()).copied()
    }

    /// Gets a script in the ABC file by index.
    pub fn get_script(self, index: usize) -> Option<Script<'gc>> {
        self.0.scripts.get(index).and_then(|s| s.get()).copied()
    }

    /// Load a string from the ABC's constant pool.
    ///
    /// This function yields an error if no such string index exists.
    ///
    /// This function yields `None` to signal string index zero, which callers
    /// are free to interpret as the context demands.
    pub fn pool_string_option(
        self,
        string_index: Index<String>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Option<AvmAtom<'gc>>, Error<'gc>> {
        if string_index.0 == 0 {
            Ok(None)
        } else {
            self.pool_string(string_index, activation).map(Some)
        }
    }

    /// Load a string from the ABC's constant pool.
    ///
    /// This function yields an error if no such string index exists, or if
    /// string index zero was passed.
    pub fn pool_string_or_err(
        self,
        string_index: Index<String>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<AvmAtom<'gc>, Error<'gc>> {
        if string_index.0 == 0 {
            let strings = &self.0.abc.constant_pool.strings;

            Err(make_error_1032(activation, 0, strings.len()))
        } else {
            self.pool_string(string_index, activation)
        }
    }

    /// Load a string from the ABC's constant pool.
    ///
    /// This function yields an error if no such string index exists.
    ///
    /// String index 0 is always `""`. If you need to instead treat 0 as
    /// something else, then please use `pool_string_option`.
    pub fn pool_string(
        self,
        string_index: Index<String>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<AvmAtom<'gc>, Error<'gc>> {
        let idx = string_index.0 as usize;
        if let Some(atom) = self.0.strings.get(idx).and_then(|a| a.get()) {
            return Ok(*atom);
        }

        let raw = if idx == 0 {
            &[]
        } else {
            let strings = &self.0.abc.constant_pool.strings;

            strings
                .get(idx - 1)
                .ok_or_else(|| make_error_1032(activation, idx, strings.len()))?
                .as_slice()
        };

        let _m91 = crate::memtag::scope(crate::memtag::AVM2_POOL_STRING);
        let atom = activation
            .strings()
            .intern_wstr(ruffle_wstr::from_utf8_bytes(raw));

        let write = Gc::write(activation.gc(), self.0);
        let strings = field!(write, TranslationUnitData, strings).as_deref();
        strings[idx].unlock().set(atom).unwrap();
        Ok(atom)
    }

    /// Retrieve a static, or non-runtime, multiname from the current constant
    /// pool.
    ///
    /// This version of the function treats index 0 as an error condition.
    pub fn pool_namespace(
        self,
        activation: &mut Activation<'_, 'gc>,
        ns_index: Index<AbcNamespace>,
    ) -> Result<Namespace<'gc>, Error<'gc>> {
        let idx = ns_index.0 as usize;
        if let Some(namespace) = self.0.namespaces.get(idx).and_then(|ns| ns.get()) {
            return Ok(*namespace);
        }

        let write = Gc::write(activation.gc(), self.0);
        let namespaces = field!(write, TranslationUnitData, namespaces).as_deref();
        let _m91 = crate::memtag::scope(crate::memtag::AVM2_POOL_NAME);
        let namespace = Namespace::from_abc_namespace(activation, self, ns_index)?;
        namespaces[idx].unlock().set(namespace).unwrap();
        Ok(namespace)
    }

    /// Retrieve a multiname from the current constant pool.
    /// The name can have a lazy component, do not pass it anywhere.
    pub fn pool_maybe_uninitialized_multiname(
        self,
        activation: &mut Activation<'_, 'gc>,
        multiname_index: Index<AbcMultiname>,
    ) -> Result<Gc<'gc, Multiname<'gc>>, Error<'gc>> {
        let idx = multiname_index.0 as usize;
        if let Some(multiname) = self.0.multinames.get(idx).and_then(|mn| mn.get()) {
            return Ok(*multiname);
        }

        let write = Gc::write(activation.gc(), self.0);
        let multinames = field!(write, TranslationUnitData, multinames).as_deref();
        let _m91 = crate::memtag::scope(crate::memtag::AVM2_POOL_NAME);
        let multiname = Multiname::from_abc_index(activation, self, multiname_index)?;
        let multiname = Gc::new(activation.gc(), multiname);
        multinames[idx].unlock().set(multiname).unwrap();
        Ok(multiname)
    }

    /// Retrieve a static, or non-runtime, multiname from the current constant
    /// pool.
    ///
    /// This version of the function treats index 0 as an error condition.
    pub fn pool_multiname_static(
        self,
        activation: &mut Activation<'_, 'gc>,
        multiname_index: Index<AbcMultiname>,
    ) -> Result<Gc<'gc, Multiname<'gc>>, Error<'gc>> {
        let multiname = self.pool_maybe_uninitialized_multiname(activation, multiname_index)?;
        if multiname.has_lazy_component() {
            return Err(format!("Multiname {} is not static", multiname_index.0).into());
        }

        Ok(multiname)
    }

    /// Retrieve a static, or non-runtime, multiname from the current constant
    /// pool.
    ///
    /// This version of the function returns None for index 0.
    pub fn pool_multiname_static_any(
        self,
        activation: &mut Activation<'_, 'gc>,
        multiname_index: Index<AbcMultiname>,
    ) -> Result<Option<Gc<'gc, Multiname<'gc>>>, Error<'gc>> {
        if multiname_index.0 == 0 {
            Ok(None)
        } else {
            self.pool_multiname_static(activation, multiname_index)
                .map(Some)
        }
    }

    /// Load an integer from the ABC's constant pool.
    ///
    /// This function yields an error if no such integer index exists, or if
    /// index zero was passed.
    pub fn pool_int_or_err(
        self,
        activation: &mut Activation<'_, 'gc>,
        int_index: Index<i32>,
    ) -> Result<i32, Error<'gc>> {
        if int_index.0 == 0 {
            let ints = &self.0.abc.constant_pool.ints;

            Err(make_error_1032(activation, 0, ints.len()))
        } else {
            self.pool_int(activation, int_index)
        }
    }

    /// Load an integer from the ABC's constant pool.
    ///
    /// This function yields an error if no such integer index exists.
    ///
    /// Integer index 0 is always 0.
    pub fn pool_int(
        self,
        activation: &mut Activation<'_, 'gc>,
        int_index: Index<i32>,
    ) -> Result<i32, Error<'gc>> {
        let idx = int_index.0 as usize;

        if idx == 0 {
            Ok(0)
        } else {
            let ints = &self.0.abc.constant_pool.ints;

            let int = ints
                .get(idx - 1)
                .ok_or_else(|| make_error_1032(activation, idx, ints.len()))?;

            Ok(*int)
        }
    }

    /// Load an unsigned integer from the ABC's constant pool.
    ///
    /// This function yields an error if no such unsigned integer index exists,
    /// or if index zero was passed.
    pub fn pool_uint_or_err(
        self,
        activation: &mut Activation<'_, 'gc>,
        uint_index: Index<u32>,
    ) -> Result<u32, Error<'gc>> {
        if uint_index.0 == 0 {
            let uints = &self.0.abc.constant_pool.uints;

            Err(make_error_1032(activation, 0, uints.len()))
        } else {
            self.pool_uint(activation, uint_index)
        }
    }

    /// Load an unsigned integer from the ABC's constant pool.
    ///
    /// This function yields an error if no such unsigned integer index exists.
    ///
    /// Unsigned integer index 0 is always 0.
    pub fn pool_uint(
        self,
        activation: &mut Activation<'_, 'gc>,
        uint_index: Index<u32>,
    ) -> Result<u32, Error<'gc>> {
        let idx = uint_index.0 as usize;

        if idx == 0 {
            Ok(0)
        } else {
            let uints = &self.0.abc.constant_pool.uints;

            let uint = uints
                .get(idx - 1)
                .ok_or_else(|| make_error_1032(activation, idx, uints.len()))?;

            Ok(*uint)
        }
    }

    /// Load a double from the ABC's constant pool.
    ///
    /// This function yields an error if no such double index exists, or if
    /// index zero was passed.
    pub fn pool_double_or_err(
        self,
        activation: &mut Activation<'_, 'gc>,
        double_index: Index<f64>,
    ) -> Result<f64, Error<'gc>> {
        if double_index.0 == 0 {
            let doubles = &self.0.abc.constant_pool.doubles;

            Err(make_error_1032(activation, 0, doubles.len()))
        } else {
            self.pool_double(activation, double_index)
        }
    }

    /// Load a double from the ABC's constant pool.
    ///
    /// This function yields an error if no such double index exists.
    ///
    /// Double index 0 is always NaN.
    pub fn pool_double(
        self,
        activation: &mut Activation<'_, 'gc>,
        double_index: Index<f64>,
    ) -> Result<f64, Error<'gc>> {
        let idx = double_index.0 as usize;

        if idx == 0 {
            Ok(f64::NAN)
        } else {
            let doubles = &self.0.abc.constant_pool.doubles;

            let double = doubles
                .get(idx - 1)
                .ok_or_else(|| make_error_1032(activation, idx, doubles.len()))?;

            Ok(*double)
        }
    }
}

/// A loaded Script from an ABC file.
#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct Script<'gc>(pub Gc<'gc, ScriptData<'gc>>);

#[derive(Clone, Collect)]
#[collect(no_drop)]
pub struct ScriptData<'gc> {
    /// The global object for the script.
    globals: Object<'gc>,

    /// The domain associated with this script.
    domain: Domain<'gc>,

    /// The initializer method to run for the script.
    init: Method<'gc>,

    /// Whether or not script initialization occurred.
    initialized: Cell<bool>,

    /// The `TranslationUnit` this script was loaded from.
    translation_unit: TranslationUnit<'gc>,
}

impl<'gc> Script<'gc> {
    /// Construct a script from a `TranslationUnit` and its script index.
    ///
    /// The returned script will be allocated, and its traits will be loaded.
    /// The caller is responsible for storing the class in the `TranslationUnit`.
    pub fn from_abc_index(
        unit: TranslationUnit<'gc>,
        script_index: u32,
        domain: Domain<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Self, Error<'gc>> {
        let abc = unit.abc();
        let script = abc
            .scripts
            .get(script_index as usize)
            .expect("Script index should be valid");

        let init = unit.load_method(script.init_method, false, activation)?;

        let globals = Script::create_globals_object(unit, script, domain, init, activation)?;

        let created_script = Self(Gc::new(
            activation.gc(),
            ScriptData {
                globals,
                domain,
                init,
                initialized: Cell::new(false),
                translation_unit: unit,
            },
        ));

        Ok(created_script)
    }

    /// Finish the script-loading process by loading traits and creating a global object.
    fn create_globals_object(
        unit: TranslationUnit<'gc>,
        script: &AbcScript,
        domain: Domain<'gc>,
        init_method: Method<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Object<'gc>, Error<'gc>> {
        let mc = activation.gc();

        let traits: Box<[Trait<'_>]> = script
            .traits
            .iter()
            .map(|abc_trait| Trait::from_abc_trait(unit, abc_trait, activation))
            .collect::<Result<_, _>>()?;

        for newtrait in &traits {
            if let TraitKind::Class { class, .. } = newtrait.kind() {
                domain.export_class(newtrait.name(), *class, mc);
            }
        }

        // Now that we have the traits, create the global class for this script
        // and use it to initialize a vtable and global object.

        let global_class = global_scope::create_class(activation, init_method, traits)?;

        let scope = ScopeChain::new(domain);
        let object_class = activation.avm2().classes().object;

        let global_obj_vtable = VTable::new(
            global_class,
            Some(object_class),
            Some(scope),
            Some(object_class.instance_vtable()),
            mc,
        );
        // If the vtable weren't valid, `global_scope::create_class` would have
        // thrown an error.
        let global_obj_vtable = global_obj_vtable.expect("Global object vtable should be valid");

        // Script initializers are always run in "interpreter mode"
        let script_init_assoc =
            MethodAssociation::classbound(global_class, Some(object_class), true);
        init_method.associate(activation, script_init_assoc)?;

        // Associate all the methods on the script
        let script_method_assoc =
            MethodAssociation::classbound(global_class, Some(object_class), false);
        global_class.bind_methods(activation, script_method_assoc)?;

        global_obj_vtable.share_proto(mc, object_class.proto()); // Mission 156 (E1)
        Ok(ScriptObject::custom_object(
            mc,
            global_class,
            object_class.proto(), // Just use Object's prototype
            global_obj_vtable,
        ))
    }

    /// Return the entrypoint for the script and the scope it should run in.
    pub fn init(self) -> (Method<'gc>, Object<'gc>, Domain<'gc>) {
        (self.0.init, self.0.globals, self.0.domain)
    }

    pub fn domain(self) -> Domain<'gc> {
        self.0.domain
    }

    pub fn translation_unit(self) -> TranslationUnit<'gc> {
        self.0.translation_unit
    }

    pub fn global_class(self) -> Class<'gc> {
        self.0.globals.instance_class()
    }

    /// Return the global scope for the script.
    ///
    /// If the script has not yet been initialized, this will initialize it on
    /// the same stack.
    #[inline]
    /// WiiFlash Mission 129: the globals when `globals` would not run the initializer (it has started), else None.
    pub fn m129_globals_ready(self) -> Option<Object<'gc>> {
        self.0.initialized.get().then_some(self.0.globals)
    }

    /// WiiFlash Mission 155 (D4): the globals object if the script has run already.
    #[inline(always)]
    pub fn m155_ready_globals(self) -> Option<Object<'gc>> {
        self.0.initialized.get().then_some(self.0.globals)
    }

    pub fn globals(self, context: &mut UpdateContext<'gc>) -> Result<Object<'gc>, Error<'gc>> {
        if !self.0.initialized.get() {
            self.0.initialized.set(true);

            Avm2::run_script_initializer(self, context)?;
        }

        Ok(self.0.globals)
    }
}

impl Debug for Script<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> Result<(), std::fmt::Error> {
        f.debug_struct("Script")
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}
