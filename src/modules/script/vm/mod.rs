//! Zero-heap, bounded-step Bruce-compatible `.js` / `.bjs` Script VM.
//!
//! Uses an explicit `Frame` stack (`MAX_CALL_DEPTH = 16`) and flat async execution loop
//! (zero async recursion, zero heap allocation) with `MAX_VARS = 32` variables, `MAX_FUNCS = 12`
//! functions, cooperative yielding every `64` steps, and hard step-limit protection against infinite loops.

use super::{
    api::{ScriptHost, ScriptVal, parse_bssid_str, parse_hex_uid},
    lexer::{Cursor, Lexer, TokenKind},
};
use core::fmt::Write;
use heapless::{String, Vec};

pub const MAX_VARS: usize = 32;
pub const MAX_FUNCS: usize = 12;
pub const MAX_CALL_DEPTH: usize = 16;
pub const MAX_ARGS: usize = 6;
pub const DEFAULT_MAX_STEPS: u32 = 50_000;
const YIELD_INTERVAL: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptError {
    SyntaxError(u16),
    UndefinedVar(u16),
    TooManyVars,
    TooManyFuncs,
    StackOverflow,
    StepLimitExceeded,
    UnsupportedCall,
    InvalidArg,
    Aborted,
}

impl ScriptError {
    pub fn format_short(self, out: &mut String<40>) {
        out.clear();
        match self {
            Self::SyntaxError(l) => {
                let _ = write!(out, "SYNTAX ERR L{}", l);
            }
            Self::UndefinedVar(l) => {
                let _ = write!(out, "UNDEF VAR L{}", l);
            }
            Self::TooManyVars => {
                let _ = out.push_str("VAR LIMIT (32)");
            }
            Self::TooManyFuncs => {
                let _ = out.push_str("FUNC LIMIT (12)");
            }
            Self::StackOverflow => {
                let _ = out.push_str("STACK OVERFLOW");
            }
            Self::StepLimitExceeded => {
                let _ = out.push_str("STEP LIMIT HIT");
            }
            Self::UnsupportedCall => {
                let _ = out.push_str("UNSUPPORTED CALL");
            }
            Self::InvalidArg => {
                let _ = out.push_str("INVALID ARG");
            }
            Self::Aborted => {
                let _ = out.push_str("ABORTED");
            }
        }
    }
}

#[derive(Clone, Debug)]
struct VarEntry {
    name: String<24>,
    val: ScriptVal,
    is_const: bool,
    scope_depth: u8,
}

#[derive(Clone, Debug)]
struct FuncDef {
    name: String<24>,
    params: Vec<String<24>, 4>,
    body_start: Cursor,
}

#[derive(Clone, Debug)]
enum Frame {
    Block {
        prev_scope: u8,
    },
    While {
        cond_start: Cursor,
        body_end: Cursor,
        prev_scope: u8,
    },
    For {
        cond_start: Cursor,
        step_start: Cursor,
        body_start: Cursor,
        body_end: Cursor,
        prev_scope: u8,
    },
    Call {
        return_cursor: Cursor,
        prev_scope: u8,
        assign_target: Option<(String<24>, bool)>,
    },
}

pub struct ScriptVm {
    vars: Vec<VarEntry, MAX_VARS>,
    funcs: Vec<FuncDef, MAX_FUNCS>,
    frames: Vec<Frame, MAX_CALL_DEPTH>,
    scope_depth: u8,
    pub steps: u32,
    max_steps: u32,
}

impl ScriptVm {
    #[cfg_attr(target_arch = "xtensa", allow(dead_code))]
    pub const fn new() -> Self {
        Self {
            vars: Vec::new(),
            funcs: Vec::new(),
            frames: Vec::new(),
            scope_depth: 0,
            steps: 0,
            max_steps: DEFAULT_MAX_STEPS,
        }
    }

    /// Initializes a `ScriptVm` directly in `.bss` without constructing a ~5.9 KiB temporary on
    /// Core 0's stack.
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub fn init_in_place(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let ptr = slot.as_mut_ptr();
        // SAFETY: Every field of `ScriptVm` is initialized via `addr_of_mut!` + `write` before
        // returning `&mut Self` from `assume_init_mut()`.
        unsafe {
            core::ptr::addr_of_mut!((*ptr).vars).write(Vec::new());
            core::ptr::addr_of_mut!((*ptr).funcs).write(Vec::new());
            core::ptr::addr_of_mut!((*ptr).frames).write(Vec::new());
            core::ptr::addr_of_mut!((*ptr).scope_depth).write(0);
            core::ptr::addr_of_mut!((*ptr).steps).write(0);
            core::ptr::addr_of_mut!((*ptr).max_steps).write(DEFAULT_MAX_STEPS);
            slot.assume_init_mut()
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_max_steps(&mut self, max_steps: u32) {
        self.max_steps = max_steps.max(1);
    }

    pub fn reset(&mut self) {
        self.vars.clear();
        self.funcs.clear();
        self.frames.clear();
        self.scope_depth = 0;
        self.steps = 0;
    }

    #[cfg(test)]
    pub fn get_var_for_test(&self, name: &str) -> Option<&ScriptVal> {
        self.lookup_var(name)
    }

    fn lookup_var(&self, name: &str) -> Option<&ScriptVal> {
        self.vars
            .iter()
            .rev()
            .find(|v| v.name.as_str() == name)
            .map(|v| &v.val)
    }

    fn set_existing_or_create(&mut self, name: &str, val: ScriptVal) -> Result<(), ScriptError> {
        if let Some(v) = self.vars.iter_mut().rev().find(|v| v.name.as_str() == name) {
            if !v.is_const {
                v.val = val;
            }
            return Ok(());
        }
        self.declare_var(name, val, false)
    }

    fn declare_var(
        &mut self,
        name: &str,
        val: ScriptVal,
        is_const: bool,
    ) -> Result<(), ScriptError> {
        if let Some(v) = self
            .vars
            .iter_mut()
            .rev()
            .find(|v| v.name.as_str() == name && v.scope_depth == self.scope_depth)
        {
            v.val = val;
            v.is_const = is_const;
            return Ok(());
        }
        let mut n: String<24> = String::new();
        for ch in name.chars().take(24) {
            let _ = n.push(ch);
        }
        self.vars
            .push(VarEntry {
                name: n,
                val,
                is_const,
                scope_depth: self.scope_depth,
            })
            .map_err(|_| ScriptError::TooManyVars)
    }

    fn pop_scope_to(&mut self, target_depth: u8) {
        while let Some(last) = self.vars.last() {
            if last.scope_depth > target_depth {
                self.vars.pop();
            } else {
                break;
            }
        }
        self.scope_depth = target_depth;
    }

    fn tick_step(&mut self, host: &mut impl ScriptHost) -> Result<bool, ScriptError> {
        if host.check_abort() {
            return Err(ScriptError::Aborted);
        }
        self.steps = self.steps.saturating_add(1);
        if self.steps > self.max_steps {
            return Err(ScriptError::StepLimitExceeded);
        }
        Ok(self.steps.is_multiple_of(YIELD_INTERVAL))
    }

}

mod eval;
mod exec;
#[cfg(test)]
mod tests;
