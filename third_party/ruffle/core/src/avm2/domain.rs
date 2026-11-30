//! Application Domains

use std::cell::{Ref, RefMut};

use crate::avm2::activation::Activation;
use crate::avm2::bytearray::ByteArrayStorage;
use crate::avm2::class::Class;
use crate::avm2::error::{Error, make_error_1065, make_error_1504};
use crate::avm2::object::{ByteArrayObject, TObject};
use crate::avm2::property_map::PropertyMap;
use crate::avm2::script::{Script, TranslationUnit};
use crate::avm2::value::Value;
use crate::avm2::{Avm2, Multiname, QName};
use crate::context::UpdateContext;
use crate::string::AvmString;
use gc_arena::barrier::unlock;
use gc_arena::lock::{Lock, OnceLock, RefLock};
use gc_arena::{Collect, Gc, GcWeak, Mutation};
use ruffle_wstr::WStr;

/// Represents a set of scripts and movies that share traits across different
/// script-global scopes.
#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct Domain<'gc>(Gc<'gc, DomainData<'gc>>);

/// Weak version of the Domain struct, used to mark children of a Domain when
/// the egui feature is enabled
#[allow(dead_code)]
#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct DomainWeak<'gc>(GcWeak<'gc, DomainData<'gc>>);

#[derive(Collect)]
#[collect(no_drop)]
struct DomainData<'gc> {
    cell: RefLock<DomainDataMut<'gc>>,

    /// The parent domain.
    parent: Option<Domain<'gc>>,

    /// The bytearray used for storing domain memory
    ///
    /// Note: While this property is optional, it is not recommended to set it
    /// to `None`. It is only optional to avoid an order-of-events problem in
    /// player globals setup (we need a global domain to put globals into, but
    /// that domain needs the bytearray global)
    domain_memory: Lock<Option<ByteArrayObject<'gc>>>,

    default_domain_memory: OnceLock<ByteArrayObject<'gc>>,
}

/// WiiFlash Mission 116 (R3): a definition or class of a game ABC that is not loaded yet: (translation unit, script
/// or class index). See `Domain::add_pending_def` / `add_pending_class`.
#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct PendingDef<'gc> {
    pub unit: TranslationUnit<'gc>,
    pub index: u32,
}

/// WiiFlash Mission 116 (R3): lazy loading of game ABC scripts and classes (on); off = Ruffle's eager loading (every
/// class and script of a DoABC tag built when the tag runs). Off switch: sd:/wiiflash/m116-lazy-off.txt /
/// m116-off.txt (Wii), WIIFLASH_M116_LAZY_OFF=1 (PC harness).
pub static WIIFLASH_M116_LAZY_ABC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 117 (C3): classes are built in their own unit's domain (avm2/script.rs TranslationUnit::load_class).
/// Off switch: sd:/wiiflash/m117-abcdomain-off.txt / m117-off.txt (Wii), WIIFLASH_M117_ABCDOMAIN_OFF=1 (PC harness).
pub static WIIFLASH_M117_CLASS_DOMAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 116 (R3) counters: [classes registered, classes loaded by lookup, scripts registered, scripts loaded by
/// lookup] (Measure / harness).
pub static WIIFLASH_M116_LAZY_COUNTS: [std::sync::atomic::AtomicU32; 4] = [const { std::sync::atomic::AtomicU32::new(0) }; 4];

#[derive(Collect)]
#[collect(no_drop)]
struct DomainDataMut<'gc> {
    /// A list of all exported definitions and the script that exported them.
    defs: PropertyMap<'gc, Script<'gc>>,

    /// A map of all Clasess defined in this domain. Used by ClassObject
    /// to perform early interface resolution.
    classes: PropertyMap<'gc, Class<'gc>>,

    /// WiiFlash Mission 116 (R3): definitions / classes registered but not loaded yet (first definer wins, as in the
    /// eager export order). An entry leaves its map when its script / class is loaded.
    pending_defs: PropertyMap<'gc, PendingDef<'gc>>,
    pending_classes: PropertyMap<'gc, PendingDef<'gc>>,

    /// All children of this domain. This is intended exclusively for
    /// use with `debug_ui`
    #[cfg(feature = "egui")]
    children: Vec<DomainWeak<'gc>>,
}

const MIN_DOMAIN_MEMORY_LENGTH: usize = 1024;

impl<'gc> Domain<'gc> {
    fn cell(self) -> Ref<'gc, DomainDataMut<'gc>> {
        Gc::as_ref(self.0).cell.borrow()
    }

    fn cell_mut(self, mc: &Mutation<'gc>) -> RefMut<'gc, DomainDataMut<'gc>> {
        unlock!(Gc::write(mc, self.0), DomainData, cell).borrow_mut()
    }

    /// Create a new domain with no parent.
    ///
    /// This is intended exclusively for creating the player globals domain,
    /// and stage domain, which are created before ByteArray is available.
    ///
    /// Note: the global domain will be created without valid domain memory.
    /// You must initialize domain memory later on after the ByteArray class is
    /// instantiated but before user code runs.
    pub fn uninitialized_domain(mc: &Mutation<'gc>, parent: Option<Domain<'gc>>) -> Domain<'gc> {
        let this = Self(Gc::new(
            mc,
            DomainData {
                cell: RefLock::new(DomainDataMut {
                    defs: PropertyMap::new(),
                    classes: PropertyMap::new(),
                    pending_defs: PropertyMap::new(),
                    pending_classes: PropertyMap::new(),
                    #[cfg(feature = "egui")]
                    children: Vec::new(),
                }),
                parent,
                domain_memory: Default::default(),
                default_domain_memory: Default::default(),
            },
        ));

        #[cfg(feature = "egui")]
        if let Some(parent) = parent {
            parent
                .cell_mut(mc)
                .children
                .push(DomainWeak(Gc::downgrade(this.0)));
        }
        this
    }

    pub fn classes(&self) -> Ref<'_, PropertyMap<'gc, Class<'gc>>> {
        Ref::map(self.0.cell.borrow(), |r| &r.classes)
    }

    pub fn is_playerglobals_domain(&self, avm2: &Avm2<'gc>) -> bool {
        std::ptr::eq(Gc::as_ptr(avm2.playerglobals_domain.0), Gc::as_ptr(self.0))
    }

    #[cfg(feature = "egui")]
    pub fn children(self, mc: &Mutation<'gc>) -> Vec<Domain<'gc>> {
        // Take this opportunity to clean up dead children.
        let mut output = Vec::new();
        self.cell_mut(mc).children.retain(|child| {
            if let Some(child_cell) = GcWeak::upgrade(child.0, mc) {
                output.push(Domain(child_cell));
                true
            } else {
                false
            }
        });
        output
    }

    /// Create a new domain with a given parent.
    ///
    /// This function must not be called before the player globals have been
    /// fully allocated.
    pub fn movie_domain(context: &mut UpdateContext<'gc>, parent: Domain<'gc>) -> Domain<'gc> {
        let domain_memory = Self::create_default_domain_memory(context);
        let this = Self(Gc::new(
            context.gc(),
            DomainData {
                cell: RefLock::new(DomainDataMut {
                    defs: PropertyMap::new(),
                    classes: PropertyMap::new(),
                    pending_defs: PropertyMap::new(),
                    pending_classes: PropertyMap::new(),
                    #[cfg(feature = "egui")]
                    children: Vec::new(),
                }),
                parent: Some(parent),
                domain_memory: Lock::new(Some(domain_memory)),
                default_domain_memory: OnceLock::from(domain_memory),
            },
        ));

        #[cfg(feature = "egui")]
        {
            parent
                .cell_mut(context.gc())
                .children
                .push(DomainWeak(Gc::downgrade(this.0)));
        }

        this
    }

    /// Get the parent of this domain
    pub fn parent_domain(self) -> Option<Domain<'gc>> {
        self.0.parent
    }

    /// Determine if something has been defined within the current domain (including parents)
    pub fn has_definition(self, name: QName<'gc>) -> bool {
        if self.cell().defs.contains_key(name) || self.cell().pending_defs.contains_key(name) {
            return true;
        }

        if let Some(parent) = self.0.parent {
            return parent.has_definition(name);
        }

        false
    }

    /// Determine if a class has been defined within the current domain (including parents)
    pub fn has_class(self, name: QName<'gc>) -> bool {
        if self.cell().classes.contains_key(name) || self.cell().pending_classes.contains_key(name) {
            return true;
        }

        if let Some(parent) = self.0.parent {
            return parent.has_class(name);
        }

        false
    }

    /// Resolve a Multiname and return the script that provided it.
    ///
    /// If a name does not exist or cannot be resolved, no script or name will
    /// be returned.
    pub fn get_defining_script(
        self,
        multiname: &Multiname<'gc>,
    ) -> Option<(QName<'gc>, Script<'gc>)> {
        if let Some(name) = multiname.local_name()
            && let Some((ns, script)) = self.cell().defs.get_with_ns_for_multiname(multiname)
        {
            let qname = QName::new(ns, name);
            return Some((qname, *script));
        }

        if let Some(parent) = self.0.parent {
            return parent.get_defining_script(multiname);
        }

        None
    }

    fn get_class_inner(self, multiname: &Multiname<'gc>) -> Option<Class<'gc>> {
        if let Some(class) = self.cell().classes.get_for_multiname(multiname) {
            return Some(*class);
        }

        if let Some(parent) = self.0.parent {
            return parent.get_class_inner(multiname);
        }

        None
    }

    pub fn get_class(
        self,
        context: &mut UpdateContext<'gc>,
        multiname: &Multiname<'gc>,
    ) -> Option<Class<'gc>> {
        self.m116_load_pending_classes(context, multiname);
        let class = self.get_class_inner(multiname);
        #[cfg(not(target_os = "rvl-ios"))]
        if class.is_none() && std::env::var_os("WIIFLASH_M117_ABCDBG").is_some() {
            let mut chain = String::new();
            let mut d = Some(self);
            while let Some(x) = d {
                let (pc, pd) = x.m116_pending();
                chain += &format!(" [{:p} classes {} pending {}/{}]", Gc::as_ptr(x.0), x.cell().classes.iter().count(), pc, pd);
                d = x.0.parent;
            }
            eprintln!("M117DBG get_class MISS {:?} chain{chain}", multiname.local_name());
        }

        if let Some(class) = class
            && let Some(param) = multiname.param()
        {
            if let Some(param) = param {
                if let Some(resolved_param) = self.get_class(context, &param) {
                    return Some(Class::with_type_param(context, class, Some(resolved_param)));
                }
                return None;
            } else {
                return Some(Class::with_type_param(context, class, None));
            }
        }

        class
    }

    /// Resolve a Multiname and return the script that provided it.
    ///
    /// If a name does not exist or cannot be resolved, an error will be thrown.
    pub fn find_defining_script(
        self,
        activation: &mut Activation<'_, 'gc>,
        multiname: &Multiname<'gc>,
    ) -> Result<(QName<'gc>, Script<'gc>), Error<'gc>> {
        match self.get_defining_script_loading(activation, multiname)? {
            Some(val) => Ok(val),
            None => Err(make_error_1065(activation, multiname)),
        }
    }

    /// Retrieve a value from this domain.
    pub fn get_defined_value(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: QName<'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let (name, script) = self.find_defining_script(activation, &name.into())?;
        let globals = script.globals(activation.context)?;

        Value::from(globals).get_property(&name.into(), activation)
    }

    /// Retrieve a value from this domain, with special handling for 'Vector.<SomeType>'.
    /// This is used by `getQualifiedClassName, ApplicationDomain.getDefinition, and ApplicationDomain.hasDefinition`.
    pub fn get_defined_value_handling_vector(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        // Special-case lookups of `Vector.<SomeType>` - these get internally converted
        // to a lookup of `Vector,` a lookup of `SomeType`, and `vector_class.apply(some_type_class)`
        if let Some(type_name) = vector_parameter_from_name(activation.gc(), name) {
            let vector_class = activation.avm2().classes().generic_vector;
            let parameter_value = self.get_defined_value_handling_vector(activation, type_name)?;

            return vector_class
                .apply(activation, &[parameter_value])
                .map(|obj| obj.into());
        }

        // If we're not hitting the special-case, just call `get_defined_value`

        let name = QName::from_qualified_name(name, activation.context);
        self.get_defined_value(activation, name)
    }

    pub fn has_defined_value_handling_vector(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: AvmString<'gc>,
    ) -> bool {
        if let Some(type_name) = vector_parameter_from_name(activation.gc(), name) {
            // avmplus just checks if the type parameter exists, so we do the same
            self.has_defined_value_handling_vector(activation, type_name)
        } else {
            let name = QName::from_qualified_name(name, activation.context);

            matches!(self.get_defining_script_loading(activation, &name.into()), Ok(Some(_)))
        }
    }

    pub fn get_defined_names(self) -> Vec<QName<'gc>> {
        // Mission 116 (R3): the caller (ApplicationDomain.getQualifiedDefinitionNames) loads everything pending first
        // (m116_load_all), so the order is the eager export order.
        self.cell()
            .defs
            .iter()
            .map(|(name, namespace, _)| QName::new(namespace, name))
            .collect()
    }

    /// Export a definition from a script into the current application domain.
    ///
    /// This does nothing if the definition already exists in this domain or a parent.
    pub fn export_definition(self, name: QName<'gc>, script: Script<'gc>, mc: &Mutation<'gc>) {
        // Mission 116 (R3): a pending name belongs to the script registered first for it; only that script exports it.
        let pending = self.cell().pending_defs.get(name).copied();
        if let Some(p) = pending {
            if p.unit.get_script(p.index as usize).is_some_and(|s| Gc::ptr_eq(s.0, script.0)) {
                let mut cell = self.cell_mut(mc);
                cell.pending_defs.remove(name);
                cell.defs.insert_at_end(name, script);
            }
            return;
        }
        if self.has_definition(name) {
            return;
        }

        self.cell_mut(mc).defs.insert_at_end(name, script);
    }

    /// Export a class into the current application domain.
    ///
    /// This does nothing if the definition already exists in this domain or a parent.
    pub fn export_class(self, export_name: QName<'gc>, class: Class<'gc>, mc: &Mutation<'gc>) {
        // Mission 116 (R3): a pending class name belongs to the class registered first for it.
        let pending = self.cell().pending_classes.get(export_name).copied();
        if let Some(p) = pending {
            if p.unit.loaded_class(p.index as usize).is_some_and(|c| c == class) {
                let mut cell = self.cell_mut(mc);
                cell.pending_classes.remove(export_name);
                cell.classes.insert_at_end(export_name, class);
            }
            return;
        }
        if self.has_class(export_name) {
            return;
        }
        self.cell_mut(mc).classes.insert_at_end(export_name, class);
    }

    /// Mission 116 (R3): registers class `index` of `unit` under `name` without loading it (first definer wins, like
    /// the eager `export_class`). Returns false when the name already exists (then nothing is registered).
    pub fn add_pending_class(self, name: QName<'gc>, unit: TranslationUnit<'gc>, index: u32, mc: &Mutation<'gc>) -> bool {
        if self.has_class(name) {
            #[cfg(not(target_os = "rvl-ios"))]
            if std::env::var_os("WIIFLASH_M117_ABCDBG").is_some() {
                eprintln!("M117DBG add_pending_class {:?} in {:p}: already known", name.local_name(), Gc::as_ptr(self.0));
            }
            return false;
        }
        self.cell_mut(mc).pending_classes.insert_at_end(name, PendingDef { unit, index });
        WIIFLASH_M116_LAZY_COUNTS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    }

    /// Mission 116 (R3): registers definition `name` of script `index` of `unit` without loading the script.
    pub fn add_pending_def(self, name: QName<'gc>, unit: TranslationUnit<'gc>, index: u32, mc: &Mutation<'gc>) -> bool {
        if self.has_definition(name) {
            return false;
        }
        self.cell_mut(mc).pending_defs.insert_at_end(name, PendingDef { unit, index });
        WIIFLASH_M116_LAZY_COUNTS[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    }

    /// Mission 116 (R3): loads every pending class matching `multiname` in this domain and its parents (all
    /// namespaces of the multiname, so the lookup that follows sees what the eager class map would hold).
    pub fn m116_load_pending_classes(self, context: &mut UpdateContext<'gc>, multiname: &Multiname<'gc>) {
        let Some(local) = multiname.local_name() else { return };
        let mut d = Some(self);
        while let Some(dom) = d {
            loop {
                let p = dom.cell().pending_classes.get_with_ns_for_multiname(multiname).map(|(ns, p)| (ns, *p));
                let Some((ns, p)) = p else { break };
                let key = QName::new(ns, local);
                let mut activation = Activation::from_domain(context, p.unit.domain());
                match p.unit.load_class(p.index, &mut activation) {
                    Ok(class) => {
                        dom.export_class(class.name(), class, activation.gc());
                        WIIFLASH_M116_LAZY_COUNTS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    Err(e) => {
                        #[cfg(not(target_os = "rvl-ios"))]
                        if std::env::var_os("WIIFLASH_M117_ABCDBG").is_some() {
                            eprintln!("M117DBG lazy class {:?} failed: {:?}", key.local_name(), e);
                        }
                        tracing::warn!("M116 lazy ABC: class {:?} failed to load: {:?}", key, e)
                    }
                }
                // a class that failed to load, or is exported under another name, must not be tried again
                if dom.cell().pending_classes.contains_key(key) {
                    dom.cell_mut(activation.gc()).pending_classes.remove(key);
                }
            }
            d = dom.0.parent;
        }
    }

    /// Mission 116 (R3): `get_defining_script` that first loads the pending scripts defining `multiname` (own domain
    /// before the parent, as the eager lookup order).
    pub fn get_defining_script_loading(
        self,
        activation: &mut Activation<'_, 'gc>,
        multiname: &Multiname<'gc>,
    ) -> Result<Option<(QName<'gc>, Script<'gc>)>, Error<'gc>> {
        let Some(local) = multiname.local_name() else {
            return Ok(self.get_defining_script(multiname));
        };
        loop {
            let p = self.cell().pending_defs.get_with_ns_for_multiname(multiname).map(|(ns, p)| (ns, *p));
            let Some((ns, p)) = p else { break };
            let key = QName::new(ns, local);
            // the script is built in its own unit's domain (as the eager DoABC load does), not the caller's
            let r = p.unit.load_script(p.index, &mut Activation::from_domain(activation.context, p.unit.domain()));
            WIIFLASH_M116_LAZY_COUNTS[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self.cell().pending_defs.contains_key(key) {
                self.cell_mut(activation.gc()).pending_defs.remove(key);
            }
            r?;
        }
        if let Some((ns, script)) = self.cell().defs.get_with_ns_for_multiname(multiname).map(|(n, s)| (n, *s)) {
            return Ok(Some((QName::new(ns, local), script)));
        }
        match self.0.parent {
            Some(parent) => parent.get_defining_script_loading(activation, multiname),
            None => Ok(None),
        }
    }

    /// Mission 116 (R3): loads everything still pending (registration order), e.g. before listing all definitions.
    pub fn m116_load_all(self, activation: &mut Activation<'_, 'gc>) -> Result<(), Error<'gc>> {
        loop {
            let p = self.cell().pending_classes.iter().next().map(|(n, ns, p)| (QName::new(ns, n), *p));
            let Some((key, p)) = p else { break };
            let r = p.unit.load_class(p.index, &mut Activation::from_domain(activation.context, p.unit.domain()));
            if let Ok(class) = r {
                self.export_class(class.name(), class, activation.gc());
            }
            if self.cell().pending_classes.contains_key(key) {
                self.cell_mut(activation.gc()).pending_classes.remove(key);
            }
            r?;
        }
        loop {
            let p = self.cell().pending_defs.iter().next().map(|(n, ns, p)| (QName::new(ns, n), *p));
            let Some((key, p)) = p else { break };
            let r = p.unit.load_script(p.index, &mut Activation::from_domain(activation.context, p.unit.domain()));
            if self.cell().pending_defs.contains_key(key) {
                self.cell_mut(activation.gc()).pending_defs.remove(key);
            }
            r?;
        }
        Ok(())
    }

    /// Mission 117 (C2 debugging, PC): identity of this domain for log lines.
    pub fn m117_ptr(self) -> *const () {
        Gc::as_ptr(self.0) as *const ()
    }

    /// Mission 116 (R3): number of pending [classes, definitions] in this domain.
    pub fn m116_pending(self) -> (usize, usize) {
        let c = self.cell();
        (c.pending_classes.iter().count(), c.pending_defs.iter().count())
    }

    pub fn defs(&self) -> Ref<'_, PropertyMap<'gc, Script<'gc>>> {
        Ref::map(self.cell(), |this| &this.defs)
    }

    pub fn is_default_domain_memory(&self) -> bool {
        let domain_memory_ptr = self.domain_memory().as_ptr();
        let default_domain_memory_ptr = self
            .0
            .default_domain_memory
            .get()
            .expect("Missing default domain memory")
            .as_ptr();
        std::ptr::eq(domain_memory_ptr, default_domain_memory_ptr)
    }

    pub fn domain_memory(self) -> ByteArrayObject<'gc> {
        self.0
            .domain_memory
            .get()
            .expect("Domain must have valid memory at all times")
    }

    pub fn set_domain_memory(
        &self,
        activation: &mut Activation<'_, 'gc>,
        domain_memory: Option<ByteArrayObject<'gc>>,
    ) -> Result<(), Error<'gc>> {
        let memory = if let Some(domain_memory) = domain_memory {
            if domain_memory.storage().len() < MIN_DOMAIN_MEMORY_LENGTH {
                return Err(make_error_1504(activation));
            }

            // We rely on negative indices into domain memory becoming positive
            // indices greater than i32::MAX due to 2's complement. If the
            // domain memory bytearray's length is never greater than i32::MAX,
            // all such negative indices will always be out of bounds, allowing
            // us to skip extra checks for indices being positive in the
            // interpreter.

            // However, this requires us to actually guarantee that all byte-
            // arrays that are used as domain memory never have a length greater
            // than i32::MAX.

            // TODO: This check should be moved somewhere to bytearray code, and
            // should throw Error #1000 from there instead of panicking.
            if domain_memory.storage().len() > i32::MAX as usize {
                panic!("Domain memory bytearray must not be larger than i32::MAX!");
            }

            domain_memory
        } else {
            let memory = self.0.default_domain_memory.get();
            *memory.expect("Default domain memory not initialized")
        };
        let write = Gc::write(activation.gc(), self.0);
        unlock!(write, DomainData, domain_memory).set(Some(memory));
        Ok(())
    }

    fn create_default_domain_memory(context: &mut UpdateContext<'gc>) -> ByteArrayObject<'gc> {
        let initial_data = vec![0; MIN_DOMAIN_MEMORY_LENGTH];
        let storage = ByteArrayStorage::from_vec(context, initial_data);
        ByteArrayObject::from_storage(context, storage)
    }

    /// Allocate the default domain memory for this domain, if it does not
    /// already exist.
    ///
    /// This function is only necessary to be called for domains created via
    /// `global_domain`. It will panic on already fully-initialized domains.
    pub fn init_default_domain_memory(self, context: &mut UpdateContext<'gc>) {
        let memory = Self::create_default_domain_memory(context);

        let write = Gc::write(context.gc(), self.0);
        match unlock!(write, DomainData, default_domain_memory).set(memory) {
            Ok(_) => unlock!(write, DomainData, domain_memory).set(Some(memory)),
            Err(_) => panic!("Already initialized domain memory!"),
        };
    }

    pub fn as_ptr(self) -> *const DomainPtr {
        Gc::as_ptr(self.0) as _
    }
}

/// Given a class name such as `Vector.<int>`, returns the Vector type
/// parameter (`int`), or `None` if the class name does not represent a
/// parametrized Vector class (e.g. `flash.display::MovieClip`).
fn vector_parameter_from_name<'gc>(
    mc: &Mutation<'gc>,
    name: AvmString<'gc>,
) -> Option<AvmString<'gc>> {
    if (name.starts_with(WStr::from_units(b"__AS3__.vec::Vector.<"))
        || name.starts_with(WStr::from_units(b"Vector.<")))
        && name.ends_with(WStr::from_units(b">"))
    {
        let start = name.find(WStr::from_units(b".<")).unwrap();

        Some(AvmString::new(mc, &name[(start + 2)..(name.len() - 1)]))
    } else {
        None
    }
}

pub enum DomainPtr {}

impl PartialEq for Domain<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(Gc::as_ptr(self.0), Gc::as_ptr(other.0))
    }
}

impl Eq for Domain<'_> {}
