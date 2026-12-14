//! The modules this binary runs. A new module is one line here (plus its
//! crate in `Cargo.toml`), in the order the tab bar should list them.

use thuis_api::AppState;
use thuis_kernel::ModuleRegistry;
use thuis_kernel::module::RegistryError;

/// Every module of the production binary.
pub fn modules() -> Result<ModuleRegistry<AppState>, RegistryError> {
    let registry = ModuleRegistry::new();
    // .register(thuis_inventory::InventoryModule)?
    // .register(thuis_returns::ReturnsModule)?
    Ok(registry)
}
