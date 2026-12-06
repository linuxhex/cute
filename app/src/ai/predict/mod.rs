//! This module contains all code relevant to Agent Predict within Panel.
//!
//! Agent Predict attempts to predict the next action the user will take in Panel.

pub(crate) mod generate_ai_input_suggestions;
pub(crate) mod generate_am_query_suggestions;
pub mod next_command_model;
pub mod prompt_suggestions;
