//! SpectreDeck: back-to-back DJing over the internet.
//!
//! The idea: no audio is streamed. Both computers hold the same track files and
//! play them locally. What travels is the *state* of each deck, written as a
//! line on a shared clock (see `model::DeckState`), so both sides compute the
//! same playhead and a late or repeated message can never cause drift.
pub mod analysis;
pub mod anlz;
pub mod app;
#[cfg(windows)]
pub mod asio;
pub mod audio;
pub mod autocue;
pub mod beats;
pub mod book;
pub mod control;
pub mod cues;
pub mod decode;
pub mod engine;
pub mod eggs;
pub mod files;
pub mod fx;
pub mod home;
pub mod keys;
pub mod library;
pub mod log;
pub mod midi;
pub mod model;
pub mod net;
pub mod node;
pub mod own;
pub mod partner;
pub mod phrases;
pub mod players;
pub mod preview;
pub mod rbmidi;
pub mod record;
pub mod screens;
pub mod stretch;
pub mod tags;
pub mod thumbs;
pub mod vdj;
