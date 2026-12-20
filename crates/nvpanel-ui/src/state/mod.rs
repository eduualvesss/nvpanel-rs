//! Tipos de estado, navegacao em arvore (5 categorias / 10 telas), formularios,
//! historico de telemetria em tempo real, logs, EDID e enum `Message` do `nvpanel-ui`.

pub mod edid;
pub mod forms;
pub mod messages;
pub mod three_d;

pub use edid::*;
pub use forms::*;
pub use messages::*;
pub use three_d::*;
