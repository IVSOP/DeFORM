// The single indirection that makes the program generic over the game: enable
// exactly one game feature and everything else refers to these three aliases.
#[cfg(any(
    all(feature = "kart", feature = "pong"),
    all(feature = "kart", feature = "shooter"),
    all(feature = "kart", feature = "shooter_airsoft"),
    all(feature = "kart", feature = "soccer"),
    all(feature = "pong", feature = "shooter"),
    all(feature = "pong", feature = "soccer"),
    all(feature = "shooter", feature = "soccer"),
    all(feature = "shooter_airsoft", feature = "pong"),
    all(feature = "shooter_airsoft", feature = "shooter"),
    all(feature = "shooter_airsoft", feature = "soccer"),
))]
compile_error!("enable exactly one game feature: `pong`, `shooter`, `shooter_airsoft`, `soccer`, or `kart`");

#[cfg(feature = "pong")]
pub use pong::pong_logic::{
    PongGame as UserLogic, PongGameState as GameState, PongInputs as Inputs,
};
#[cfg(feature = "shooter")]
pub use shooter::shooter_logic::{
    ShooterGame as UserLogic, ShooterGameState as GameState, ShooterInputs as Inputs,
};
#[cfg(feature = "soccer")]
pub use soccer::soccer_logic::{
    SoccerGame as UserLogic, SoccerGameState as GameState, SoccerInputs as Inputs,
};

#[cfg(feature = "shooter_airsoft")]
pub use shooter_airsoft::shooter_logic::{
    ShooterGame as UserLogic, ShooterGameState as GameState, ShooterInputs as Inputs,
};

#[cfg(not(any(feature = "pong", feature = "soccer", feature = "shooter", feature = "shooter_airsoft", feature = "kart")))]
compile_error!("enable exactly one game feature: `pong`, `shooter`, `shooter_airsoft`, `soccer`, or `kart`");

#[cfg(feature = "kart")]
pub use kart::logic::{KartGame as UserLogic, RaceState as GameState, KartInputs as Inputs};
