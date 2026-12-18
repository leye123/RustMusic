pub mod errors;
pub mod capabilities;
pub mod traits;
pub mod manager;
pub mod kugou;
pub mod netease;

pub use manager::{ProviderManager, ProviderSummary};
pub use errors::ProviderError;
