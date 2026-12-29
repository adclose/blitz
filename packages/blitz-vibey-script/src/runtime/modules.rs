//! ES module loading, caching, and evaluation.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use blitz_dom::csp::Purpose;
use boa_engine::builtins::promise::PromiseState;
use boa_engine::job::NativeAsyncJob;
use boa_engine::module::{Module, ModuleLoader, ModuleRequest, Referrer};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, Source, js_string};
use url::Url;

use super::scripts::{SourceRequest, SourceResult, Sources};
use super::{ScriptRuntime, events::report_js_error};

enum Entry {
    Loading(u64),
    /// Not parsed yet
    Source(SourceResult),
    Loaded(Module),
    Failed(String),
    /// Has thrown an error, such as for invalid syntax
    Thrown(JsError),
}

/// A [`ModuleLoader`] which gets ES modules from the document's [`Sources`], resolving specifiers
/// as URLs (relative to the importing module, or to the document base URL).
///
/// Everything that a module imports is loaded at the same time, before the module runs.
pub(crate) struct BlitzModuleLoader {
    /// That of the scripts that are modules, which counts for what they import too
    nonce: RefCell<Option<String>>,
    sources: Rc<Sources>,
    base_url: Option<Url>,
    /// All modules by their URL, each of which exists once
    modules: RefCell<HashMap<Url, Entry>>,
    /// The `import()`s that wait for a module
    imports: RefCell<Vec<(Url, NativeAsyncJob)>>,
}

impl BlitzModuleLoader {
    pub(super) fn new(sources: Rc<Sources>, base_url: Option<Url>) -> Self {
        Self {
            nonce: RefCell::default(),
            sources,
            base_url,
            modules: RefCell::new(HashMap::new()),
            imports: RefCell::default(),
        }
    }

    pub(super) fn set_nonce(&self, nonce: Option<String>) {
        *self.nonce.borrow_mut() = nonce;
    }

    fn resolve(&self, referrer: Option<&Path>, specifier: &str) -> Option<Url> {
        if let Ok(url) = Url::parse(specifier) {
            return Some(url);
        }
        let referrer_url = referrer
            .and_then(Path::to_str)
            .and_then(|path| Url::parse(path).ok());
        let base = referrer_url.or_else(|| self.base_url.clone())?;
        base.join(specifier).ok()
    }

    /// The URLs of the modules that `module` imports itself
    fn imports(&self, module: &Module) -> Vec<Url> {
        let requests = module.requests();
        requests
            .iter()
            .filter_map(|request| {
                let specifier = request.specifier().to_std_string_escaped();
                self.resolve(module.path(), &specifier)
            })
            .collect()
    }

    /// Start to load a module, unless that has happened already.
    pub(super) fn request(&self, url: &Url) {
        if self.modules.borrow().contains_key(url) {
            return;
        }
        let nonce = self.nonce.borrow();
        let purpose = Purpose {
            nonce: nonce.as_deref(),
            is_by_script: true,
            ..Purpose::new("script-src-elem")
        };
        let entry = match self.sources.request(url, true, None, &purpose) {
            SourceRequest::Done(result) => Entry::Source(result),
            SourceRequest::Pending(id) => Entry::Loading(id),
        };
        self.modules.borrow_mut().insert(url.clone(), entry);
    }

    pub(super) fn request_imports(&self, module: &Module) {
        for url in self.imports(module) {
            self.request(&url);
        }
    }

    /// Parse the modules that have arrived, and start to load what they import.
    pub(super) fn process_arrived(&self, context: &mut Context) {
        loop {
            let mut arrived = Vec::new();
            for (url, entry) in self.modules.borrow_mut().iter_mut() {
                if let Entry::Loading(id) = entry
                    && let Some(result) = self.sources.take(*id)
                {
                    *entry = Entry::Source(result);
                }
                if let Entry::Source(source) = entry {
                    let source = std::mem::replace(source, Err(String::new()));
                    arrived.push((url.clone(), source));
                }
            }
            if arrived.is_empty() {
                return;
            }
            for (url, source) in arrived {
                let entry = match source {
                    Ok(code) => {
                        let path = Some(Path::new(url.as_str()));
                        let source = Source::from_reader(code.as_bytes(), path);
                        match Module::parse(source, None, context) {
                            Ok(module) => Entry::Loaded(module),
                            Err(error) => Entry::Thrown(error),
                        }
                    }
                    Err(error) => Entry::Failed(error),
                };
                let module = match &entry {
                    Entry::Loaded(module) => Some(module.clone()),
                    _ => None,
                };
                self.modules.borrow_mut().insert(url, entry);
                if let Some(module) = module {
                    self.request_imports(&module);
                }
            }
        }
    }

    /// Visit `urls` and all modules that they import, until `visit` returns `false`.
    fn visit(&self, urls: Vec<Url>, mut visit: impl FnMut(&Url, Option<&Entry>) -> bool) {
        let modules = self.modules.borrow();
        let mut seen: HashSet<Url> = HashSet::new();
        let mut stack = urls;
        while let Some(url) = stack.pop() {
            if seen.contains(&url) {
                continue;
            }
            let entry = modules.get(&url);
            if !visit(&url, entry) {
                return;
            }
            if let Some(Entry::Loaded(module)) = entry {
                stack.extend(self.imports(module));
            }
            seen.insert(url);
        }
    }

    fn are_loaded(&self, urls: Vec<Url>) -> bool {
        let mut are_loaded = true;
        self.visit(urls, |_, entry| {
            are_loaded = !matches!(entry, None | Some(Entry::Loading(_) | Entry::Source(_)));
            are_loaded
        });
        are_loaded
    }

    /// Whether nothing is left to load for a module, including all that it imports
    pub(super) fn is_loaded(&self, url: &Url) -> bool {
        self.are_loaded(vec![url.clone()])
    }

    pub(super) fn is_new_or_loaded(&self, url: &Url) -> bool {
        !self.modules.borrow().contains_key(url) || self.is_loaded(url)
    }

    pub(super) fn has_imports(&self, module: &Module) -> bool {
        self.are_loaded(self.imports(module))
    }

    /// Why something that a module imports couldn't be loaded, if so
    pub(super) fn import_error(&self, module: &Module) -> Option<String> {
        let mut error = None;
        self.visit(self.imports(module), |url, entry| {
            if let Some(Entry::Failed(reason)) = entry {
                error = Some(format!("failed to fetch module {url}: {reason}"));
            }
            error.is_none()
        });
        error
    }

    /// A module that has been loaded, or why it couldn't be
    pub(super) fn get(&self, url: &Url) -> Option<Result<Module, ModuleError>> {
        match self.modules.borrow().get(url)? {
            Entry::Loading(_) | Entry::Source(_) => None,
            Entry::Loaded(module) => Some(Ok(module.clone())),
            Entry::Failed(error) => Some(Err(ModuleError::Failed(error.clone()))),
            Entry::Thrown(error) => Some(Err(ModuleError::Thrown(error.clone()))),
        }
    }

    /// Take the `import()`s whose modules have been loaded.
    pub(super) fn take_loaded_imports(&self) -> Vec<NativeAsyncJob> {
        let mut imports = self.imports.borrow_mut();
        imports
            .extract_if(.., |(url, _)| self.is_loaded(url))
            .map(|(_, job)| job)
            .collect()
    }

    pub(super) fn has_loaded_imports(&self) -> bool {
        let imports = self.imports.borrow();
        imports.iter().any(|(url, _)| self.is_loaded(url))
    }

    /// Load a module and all that it imports, however long that takes. Usually, that has happened
    /// already.
    fn load_blocking(&self, url: &Url, context: &mut Context) -> JsResult<Module> {
        self.request(url);
        self.process_arrived(context);
        while !self.is_loaded(url) {
            if !self.sources.wait() {
                break;
            }
            self.process_arrived(context);
        }
        let reason = match self.get(url) {
            Some(Ok(module)) => return Ok(module),
            Some(Err(ModuleError::Thrown(error))) => return Err(error),
            Some(Err(ModuleError::Failed(reason))) => reason,
            None => "it took too long".to_string(),
        };
        Err(JsNativeError::typ()
            .with_message(format!("failed to fetch module {url}: {reason}"))
            .into())
    }
}

/// Each document has a [`BlitzModuleLoader`] of its own. This asks the one of the current realm.
pub(super) struct PageModuleLoader;

impl PageModuleLoader {
    fn current(context: &Context) -> Option<Rc<BlitzModuleLoader>> {
        let ctx = crate::dom::current_ctx(context)?;
        ctx.state.borrow().module_loader.clone()
    }
}

impl ModuleLoader for PageModuleLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let loader = Self::current(&context.borrow());
        match loader {
            Some(loader) => {
                loader
                    .load_imported_module(referrer, request, context)
                    .await
            }
            None => Err(JsNativeError::typ()
                .with_message("the document is gone")
                .into()),
        }
    }

    fn start_dynamic_import(
        self: Rc<Self>,
        referrer: &Referrer,
        request: &ModuleRequest,
        job: NativeAsyncJob,
        context: &mut Context,
    ) -> Option<NativeAsyncJob> {
        match Self::current(context) {
            Some(loader) => loader.start_dynamic_import(referrer, request, job, context),
            None => Some(job),
        }
    }

    fn init_import_meta(
        self: Rc<Self>,
        import_meta: &JsObject,
        module: &Module,
        context: &mut Context,
    ) {
        if let Some(loader) = Self::current(context) {
            loader.init_import_meta(import_meta, module, context);
        }
    }
}

/// Why there is no module
pub(super) enum ModuleError {
    Failed(String),
    Thrown(JsError),
}

impl ModuleLoader for BlitzModuleLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let specifier = request.specifier().to_std_string_escaped();
        let url = self.resolve(referrer.path(), &specifier).ok_or_else(|| {
            JsError::from(
                JsNativeError::typ()
                    .with_message(format!("could not resolve module specifier {specifier:?}")),
            )
        })?;
        self.load_blocking(&url, &mut context.borrow_mut())
    }

    fn start_dynamic_import(
        self: Rc<Self>,
        referrer: &Referrer,
        request: &ModuleRequest,
        job: NativeAsyncJob,
        context: &mut Context,
    ) -> Option<NativeAsyncJob> {
        let specifier = request.specifier().to_std_string_escaped();
        let Some(url) = self.resolve(referrer.path(), &specifier) else {
            return Some(job);
        };
        self.request(&url);
        self.process_arrived(context);
        if self.is_loaded(&url) {
            return Some(job);
        }
        self.imports.borrow_mut().push((url, job));
        None
    }

    fn init_import_meta(
        self: Rc<Self>,
        import_meta: &JsObject,
        module: &Module,
        context: &mut Context,
    ) {
        if let Some(url) = module.path().and_then(Path::to_str) {
            let url = JsString::from(url);
            let _ = import_meta.create_data_property(js_string!("url"), url, context);
        }
    }
}

impl ScriptRuntime {
    /// Parse a module in the document, whose imports are relative to `url`.
    pub fn parse_module(&mut self, code: &str, url: Option<&Url>) -> JsResult<Module> {
        let path = url.map(|url| Path::new(url.as_str()));
        let source = Source::from_reader(code.as_bytes(), path);
        Module::parse(source, None, &mut self.context)
    }

    /// Evaluate an ES module. Uncaught errors are logged (but not propagated), matching
    /// [`eval`](Self::eval).
    pub fn eval_module(&mut self, module: &Module, description: &str) {
        let promise = module.load_link_evaluate(&mut self.context);
        self.run_jobs(description);
        self.running_modules
            .push((promise, description.to_string()));
        self.report_module_errors();
    }

    /// Report the errors of modules, which may still be waiting for something with `await`.
    pub(super) fn report_module_errors(&mut self) {
        let mut errors = Vec::new();
        self.running_modules
            .retain(|(promise, description)| match promise.state() {
                PromiseState::Pending => true,
                PromiseState::Fulfilled(_) => false,
                PromiseState::Rejected(reason) => {
                    errors.push((JsError::from_opaque(reason), description.clone()));
                    false
                }
            });
        for (error, description) in errors {
            report_js_error(&self.ctx, &mut self.context, &description, &error);
        }
    }
}
