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

    /// Runs a Bruce-compatible `.js` / `.bjs` script cooperatively.
    pub async fn run(&mut self, src: &str, host: &mut impl ScriptHost) -> Result<(), ScriptError> {
        self.reset();
        let mut lex = Lexer::new(src);

        loop {
            if self.tick_step(host)? {
                host.yield_step().await;
            }

            let tok = lex.peek().map_err(ScriptError::SyntaxError)?;
            match tok.kind {
                TokenKind::Eof => {
                    if self.frames.is_empty() {
                        return Ok(());
                    }
                    return Err(ScriptError::SyntaxError(tok.line));
                }
                TokenKind::Semi => {
                    let _ = lex.next_token();
                }
                TokenKind::RBrace => {
                    let _ = lex.next_token();
                    self.handle_rbrace(&mut lex, host).await?;
                }
                TokenKind::LBrace => {
                    let _ = lex.next_token();
                    let prev_scope = self.scope_depth;
                    self.scope_depth = self.scope_depth.saturating_add(1);
                    self.frames
                        .push(Frame::Block { prev_scope })
                        .map_err(|_| ScriptError::StackOverflow)?;
                }
                TokenKind::Let | TokenKind::Var | TokenKind::Const => {
                    let is_const = matches!(tok.kind, TokenKind::Const);
                    let _ = lex.next_token();
                    let name = match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                        TokenKind::Ident(id) => id,
                        _ => return Err(ScriptError::SyntaxError(lex.line())),
                    };
                    let mut val = ScriptVal::Null;
                    if matches!(
                        lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                        TokenKind::Assign
                    ) {
                        let _ = lex.next_token();
                        if let Some((fn_idx, args)) = self.try_parse_user_call(&mut lex, host).await?
                        {
                            self.consume_optional_semi(&mut lex)?;
                            self.enter_user_call(
                                &mut lex,
                                fn_idx,
                                &args,
                                Some((name, is_const)),
                            )?;
                            continue;
                        }
                        val = self.eval_expr(&mut lex, host).await?;
                    }
                    self.consume_optional_semi(&mut lex)?;
                    self.declare_var(name.as_str(), val, is_const)?;
                }
                TokenKind::Function => {
                    self.parse_function_def(&mut lex)?;
                }
                TokenKind::If => {
                    self.exec_if(&mut lex, host).await?;
                }
                TokenKind::Else => {
                    // Only reached right after a taken `if` branch finished its `}`.
                    let _ = lex.next_token();
                    if matches!(
                        lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                        TokenKind::If
                    ) {
                        self.skip_if_chain(&mut lex)?;
                    } else {
                        self.skip_stmt_or_block(&mut lex)?;
                    }
                }
                TokenKind::While => {
                    self.exec_while(&mut lex, host).await?;
                }
                TokenKind::For => {
                    self.exec_for(&mut lex, host).await?;
                }
                TokenKind::Return => {
                    let _ = lex.next_token();
                    let ret_val = match lex.peek().map_err(ScriptError::SyntaxError)?.kind {
                        TokenKind::Semi | TokenKind::RBrace | TokenKind::Eof => ScriptVal::Null,
                        _ => self.eval_expr(&mut lex, host).await?,
                    };
                    self.consume_optional_semi(&mut lex)?;
                    self.do_return(&mut lex, ret_val)?;
                }
                TokenKind::Break => {
                    let _ = lex.next_token();
                    self.consume_optional_semi(&mut lex)?;
                    self.do_break(&mut lex)?;
                }
                TokenKind::Continue => {
                    let _ = lex.next_token();
                    self.consume_optional_semi(&mut lex)?;
                    self.do_continue(&mut lex, host).await?;
                }
                _ => {
                    // Check assignment or user function call statement
                    let saved = lex.save();
                    if let TokenKind::Ident(id) = tok.kind {
                        let _ = lex.next_token();
                        let next = lex.peek().map_err(ScriptError::SyntaxError)?.kind;
                        match next {
                            TokenKind::Assign => {
                                let _ = lex.next_token();
                                if let Some((fn_idx, args)) =
                                    self.try_parse_user_call(&mut lex, host).await?
                                {
                                    self.consume_optional_semi(&mut lex)?;
                                    self.enter_user_call(
                                        &mut lex,
                                        fn_idx,
                                        &args,
                                        Some((id, false)),
                                    )?;
                                    continue;
                                }
                                let rhs = self.eval_expr(&mut lex, host).await?;
                                self.consume_optional_semi(&mut lex)?;
                                self.set_existing_or_create(id.as_str(), rhs)?;
                                continue;
                            }
                            TokenKind::PlusAssign | TokenKind::MinusAssign => {
                                let is_add = matches!(next, TokenKind::PlusAssign);
                                let _ = lex.next_token();
                                let rhs = self.eval_expr(&mut lex, host).await?;
                                self.consume_optional_semi(&mut lex)?;
                                let cur = self
                                    .lookup_var(id.as_str())
                                    .cloned()
                                    .unwrap_or(ScriptVal::Int(0));
                                let next_val = if is_add {
                                    Self::add_vals(&cur, &rhs)
                                } else {
                                    ScriptVal::Int(cur.as_i32().wrapping_sub(rhs.as_i32()))
                                };
                                self.set_existing_or_create(id.as_str(), next_val)?;
                                continue;
                            }
                            TokenKind::PlusPlus | TokenKind::MinusMinus => {
                                let delta = if matches!(next, TokenKind::PlusPlus) {
                                    1
                                } else {
                                    -1
                                };
                                let _ = lex.next_token();
                                self.consume_optional_semi(&mut lex)?;
                                let cur = self
                                    .lookup_var(id.as_str())
                                    .map(|v| v.as_i32())
                                    .unwrap_or(0);
                                self.set_existing_or_create(
                                    id.as_str(),
                                    ScriptVal::Int(cur.wrapping_add(delta)),
                                )?;
                                continue;
                            }
                            TokenKind::LParen => {
                                lex.restore(saved);
                                if let Some((fn_idx, args)) =
                                    self.try_parse_user_call(&mut lex, host).await?
                                {
                                    self.consume_optional_semi(&mut lex)?;
                                    self.enter_user_call(&mut lex, fn_idx, &args, None)?;
                                    continue;
                                }
                            }
                            _ => {
                                lex.restore(saved);
                            }
                        }
                    }
                    let _ = self.eval_expr(&mut lex, host).await?;
                    self.consume_optional_semi(&mut lex)?;
                }
            }
        }
    }

    fn consume_optional_semi(&self, lex: &mut Lexer<'_>) -> Result<(), ScriptError> {
        if matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::Semi
        ) {
            let _ = lex.next_token();
        }
        Ok(())
    }

    fn expect(&self, lex: &mut Lexer<'_>, expected: TokenKind) -> Result<(), ScriptError> {
        let tok = lex.next_token().map_err(ScriptError::SyntaxError)?;
        if tok.kind == expected {
            Ok(())
        } else {
            Err(ScriptError::SyntaxError(tok.line))
        }
    }

    fn parse_function_def(&mut self, lex: &mut Lexer<'_>) -> Result<(), ScriptError> {
        let _ = lex.next_token(); // 'function'
        let name = match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
            TokenKind::Ident(id) => id,
            _ => return Err(ScriptError::SyntaxError(lex.line())),
        };
        self.expect(lex, TokenKind::LParen)?;
        let mut params: Vec<String<24>, 4> = Vec::new();
        while !matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::RParen | TokenKind::Eof
        ) {
            if let TokenKind::Ident(p) = lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                let _ = params.push(p);
            } else {
                return Err(ScriptError::SyntaxError(lex.line()));
            }
            if matches!(
                lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                TokenKind::Comma
            ) {
                let _ = lex.next_token();
            }
        }
        self.expect(lex, TokenKind::RParen)?;
        self.expect(lex, TokenKind::LBrace)?;
        let body_start = lex.save();
        self.skip_until_matching_rbrace(lex)?;
        if let Some(existing) = self.funcs.iter_mut().find(|f| f.name == name) {
            existing.params = params;
            existing.body_start = body_start;
            return Ok(());
        }
        self.funcs
            .push(FuncDef {
                name,
                params,
                body_start,
            })
            .map_err(|_| ScriptError::TooManyFuncs)
    }

    async fn try_parse_user_call(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<Option<(usize, Vec<ScriptVal, MAX_ARGS>)>, ScriptError> {
        let saved = lex.save();
        let TokenKind::Ident(name) = lex.next_token().map_err(ScriptError::SyntaxError)?.kind
        else {
            lex.restore(saved);
            return Ok(None);
        };
        if !matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::LParen
        ) {
            lex.restore(saved);
            return Ok(None);
        }
        let Some(fn_idx) = self.funcs.iter().position(|f| f.name == name) else {
            lex.restore(saved);
            return Ok(None);
        };
        let _ = lex.next_token(); // '('
        let args = self.parse_call_args(lex, host).await?;
        Ok(Some((fn_idx, args)))
    }

    fn enter_user_call(
        &mut self,
        lex: &mut Lexer<'_>,
        fn_idx: usize,
        args: &[ScriptVal],
        assign_target: Option<(String<24>, bool)>,
    ) -> Result<(), ScriptError> {
        let return_cursor = lex.save();
        let prev_scope = self.scope_depth;
        self.scope_depth = self.scope_depth.saturating_add(1);
        let fdef = self.funcs[fn_idx].clone();
        for (i, p) in fdef.params.iter().enumerate() {
            let val = args.get(i).cloned().unwrap_or(ScriptVal::Null);
            self.declare_var(p.as_str(), val, false)?;
        }
        self.frames
            .push(Frame::Call {
                return_cursor,
                prev_scope,
                assign_target,
            })
            .map_err(|_| ScriptError::StackOverflow)?;
        lex.restore(fdef.body_start);
        Ok(())
    }

    async fn exec_if(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<(), ScriptError> {
        let _ = lex.next_token(); // 'if'
        self.expect(lex, TokenKind::LParen)?;
        let cond = self.eval_expr(lex, host).await?.as_bool();
        self.expect(lex, TokenKind::RParen)?;

        if cond {
            if matches!(
                lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                TokenKind::LBrace
            ) {
                let _ = lex.next_token();
                let prev_scope = self.scope_depth;
                self.scope_depth = self.scope_depth.saturating_add(1);
                self.frames
                    .push(Frame::Block { prev_scope })
                    .map_err(|_| ScriptError::StackOverflow)?;
            }
            // Single-statement `if` without braces executes directly on next loop tick.
        } else {
            self.skip_stmt_or_block(lex)?;
            if matches!(
                lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                TokenKind::Else
            ) {
                let _ = lex.next_token();
                if matches!(
                    lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                    TokenKind::LBrace
                ) {
                    let _ = lex.next_token();
                    let prev_scope = self.scope_depth;
                    self.scope_depth = self.scope_depth.saturating_add(1);
                    self.frames
                        .push(Frame::Block { prev_scope })
                        .map_err(|_| ScriptError::StackOverflow)?;
                }
            }
        }
        Ok(())
    }

    async fn exec_while(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<(), ScriptError> {
        let _ = lex.next_token(); // 'while'
        self.expect(lex, TokenKind::LParen)?;
        let cond_start = lex.save();
        let cond = self.eval_expr(lex, host).await?.as_bool();
        self.expect(lex, TokenKind::RParen)?;
        self.expect(lex, TokenKind::LBrace)?;
        let body_start = lex.save();
        self.skip_until_matching_rbrace(lex)?;
        let body_end = lex.save();

        if cond {
            let prev_scope = self.scope_depth;
            self.scope_depth = self.scope_depth.saturating_add(1);
            self.frames
                .push(Frame::While {
                    cond_start,
                    body_end,
                    prev_scope,
                })
                .map_err(|_| ScriptError::StackOverflow)?;
            lex.restore(body_start);
        }
        Ok(())
    }

    async fn exec_for(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<(), ScriptError> {
        let _ = lex.next_token(); // 'for'
        self.expect(lex, TokenKind::LParen)?;
        let prev_scope = self.scope_depth;
        self.scope_depth = self.scope_depth.saturating_add(1);

        // Init clause
        let tok = lex.peek().map_err(ScriptError::SyntaxError)?;
        if !matches!(tok.kind, TokenKind::Semi) {
            if matches!(tok.kind, TokenKind::Let | TokenKind::Var) {
                let _ = lex.next_token();
                let name = match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                    TokenKind::Ident(id) => id,
                    _ => return Err(ScriptError::SyntaxError(lex.line())),
                };
                self.expect(lex, TokenKind::Assign)?;
                let val = self.eval_expr(lex, host).await?;
                self.declare_var(name.as_str(), val, false)?;
            } else {
                self.exec_simple_assign_or_expr(lex, host).await?;
            }
        }
        self.expect(lex, TokenKind::Semi)?;

        // Condition clause
        let cond_start = lex.save();
        let cond = if matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::Semi
        ) {
            true
        } else {
            self.eval_expr(lex, host).await?.as_bool()
        };
        self.expect(lex, TokenKind::Semi)?;

        // Step clause (recorded and skipped until end of first iteration)
        let step_start = lex.save();
        self.skip_until_rparen(lex)?;
        self.expect(lex, TokenKind::LBrace)?;
        let body_start = lex.save();
        self.skip_until_matching_rbrace(lex)?;
        let body_end = lex.save();

        if cond {
            self.frames
                .push(Frame::For {
                    cond_start,
                    step_start,
                    body_start,
                    body_end,
                    prev_scope,
                })
                .map_err(|_| ScriptError::StackOverflow)?;
            lex.restore(body_start);
        } else {
            self.pop_scope_to(prev_scope);
        }
        Ok(())
    }

    async fn exec_simple_assign_or_expr(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<(), ScriptError> {
        let saved = lex.save();
        if let TokenKind::Ident(id) = lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
            let next = lex.peek().map_err(ScriptError::SyntaxError)?.kind;
            match next {
                TokenKind::Assign => {
                    let _ = lex.next_token();
                    let val = self.eval_expr(lex, host).await?;
                    self.set_existing_or_create(id.as_str(), val)?;
                    return Ok(());
                }
                TokenKind::PlusAssign | TokenKind::MinusAssign => {
                    let is_add = matches!(next, TokenKind::PlusAssign);
                    let _ = lex.next_token();
                    let rhs = self.eval_expr(lex, host).await?;
                    let cur = self
                        .lookup_var(id.as_str())
                        .cloned()
                        .unwrap_or(ScriptVal::Int(0));
                    let next_val = if is_add {
                        Self::add_vals(&cur, &rhs)
                    } else {
                        ScriptVal::Int(cur.as_i32().wrapping_sub(rhs.as_i32()))
                    };
                    self.set_existing_or_create(id.as_str(), next_val)?;
                    return Ok(());
                }
                TokenKind::PlusPlus | TokenKind::MinusMinus => {
                    let delta = if matches!(next, TokenKind::PlusPlus) {
                        1
                    } else {
                        -1
                    };
                    let _ = lex.next_token();
                    let cur = self
                        .lookup_var(id.as_str())
                        .map(|v| v.as_i32())
                        .unwrap_or(0);
                    self.set_existing_or_create(
                        id.as_str(),
                        ScriptVal::Int(cur.wrapping_add(delta)),
                    )?;
                    return Ok(());
                }
                _ => {}
            }
        }
        lex.restore(saved);
        let _ = self.eval_expr(lex, host).await?;
        Ok(())
    }

    async fn handle_rbrace(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<(), ScriptError> {
        let Some(frame) = self.frames.pop() else {
            return Err(ScriptError::SyntaxError(lex.line()));
        };
        match frame {
            Frame::Block { prev_scope } => {
                self.pop_scope_to(prev_scope);
            }
            Frame::While {
                cond_start,
                body_end,
                prev_scope,
            } => {
                self.pop_scope_to(prev_scope);
                lex.restore(cond_start);
                let cond = self.eval_expr(lex, host).await?.as_bool();
                if cond {
                    self.expect(lex, TokenKind::RParen)?;
                    self.expect(lex, TokenKind::LBrace)?;
                    self.scope_depth = self.scope_depth.saturating_add(1);
                    self.frames
                        .push(Frame::While {
                            cond_start,
                            body_end,
                            prev_scope,
                        })
                        .map_err(|_| ScriptError::StackOverflow)?;
                } else {
                    lex.restore(body_end);
                }
            }
            Frame::For {
                cond_start,
                step_start,
                body_start,
                body_end,
                prev_scope,
            } => {
                // Execute step clause while loop variable is still in scope
                lex.restore(step_start);
                if !matches!(
                    lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                    TokenKind::RParen
                ) {
                    self.exec_simple_assign_or_expr(lex, host).await?;
                }
                lex.restore(cond_start);
                let cond = if matches!(
                    lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                    TokenKind::Semi
                ) {
                    true
                } else {
                    self.eval_expr(lex, host).await?.as_bool()
                };
                if cond {
                    self.frames
                        .push(Frame::For {
                            cond_start,
                            step_start,
                            body_start,
                            body_end,
                            prev_scope,
                        })
                        .map_err(|_| ScriptError::StackOverflow)?;
                    lex.restore(body_start);
                } else {
                    self.pop_scope_to(prev_scope);
                    lex.restore(body_end);
                }
            }
            Frame::Call {
                return_cursor,
                prev_scope,
                assign_target,
            } => {
                self.pop_scope_to(prev_scope);
                if let Some((name, is_const)) = assign_target {
                    if is_const {
                        self.declare_var(name.as_str(), ScriptVal::Null, true)?;
                    } else {
                        self.set_existing_or_create(name.as_str(), ScriptVal::Null)?;
                    }
                }
                lex.restore(return_cursor);
            }
        }
        Ok(())
    }

    fn do_return(&mut self, lex: &mut Lexer<'_>, ret_val: ScriptVal) -> Result<(), ScriptError> {
        while let Some(frame) = self.frames.pop() {
            if let Frame::Call {
                return_cursor,
                prev_scope,
                assign_target,
            } = frame
            {
                self.pop_scope_to(prev_scope);
                if let Some((name, is_const)) = assign_target {
                    if is_const {
                        self.declare_var(name.as_str(), ret_val, true)?;
                    } else {
                        self.set_existing_or_create(name.as_str(), ret_val)?;
                    }
                }
                lex.restore(return_cursor);
                return Ok(());
            }
        }
        // Top-level return ends script cleanly by advancing to EOF
        while !matches!(
            lex.next_token().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::Eof
        ) {}
        Ok(())
    }

    fn do_break(&mut self, lex: &mut Lexer<'_>) -> Result<(), ScriptError> {
        while let Some(frame) = self.frames.pop() {
            match frame {
                Frame::While {
                    body_end,
                    prev_scope,
                    ..
                }
                | Frame::For {
                    body_end,
                    prev_scope,
                    ..
                } => {
                    self.pop_scope_to(prev_scope);
                    lex.restore(body_end);
                    return Ok(());
                }
                Frame::Block { prev_scope } => {
                    self.pop_scope_to(prev_scope);
                }
                Frame::Call { .. } => {
                    return Err(ScriptError::SyntaxError(lex.line()));
                }
            }
        }
        Err(ScriptError::SyntaxError(lex.line()))
    }

    async fn do_continue(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<(), ScriptError> {
        while let Some(frame) = self.frames.last().cloned() {
            match frame {
                Frame::Block { prev_scope } => {
                    self.frames.pop();
                    self.pop_scope_to(prev_scope);
                }
                Frame::While { .. } | Frame::For { .. } => {
                    return self.handle_rbrace(lex, host).await;
                }
                Frame::Call { .. } => return Err(ScriptError::SyntaxError(lex.line())),
            }
        }
        Err(ScriptError::SyntaxError(lex.line()))
    }

    fn skip_until_matching_rbrace(&self, lex: &mut Lexer<'_>) -> Result<(), ScriptError> {
        let mut depth: u16 = 1;
        while depth > 0 {
            match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                TokenKind::LBrace => depth = depth.saturating_add(1),
                TokenKind::RBrace => depth -= 1,
                TokenKind::Eof => return Err(ScriptError::SyntaxError(lex.line())),
                _ => {}
            }
        }
        Ok(())
    }

    fn skip_until_rparen(&self, lex: &mut Lexer<'_>) -> Result<(), ScriptError> {
        let mut depth: u16 = 1;
        while depth > 0 {
            match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                TokenKind::LParen => depth = depth.saturating_add(1),
                TokenKind::RParen => depth -= 1,
                TokenKind::Eof => return Err(ScriptError::SyntaxError(lex.line())),
                _ => {}
            }
        }
        Ok(())
    }

    fn skip_stmt_or_block(&self, lex: &mut Lexer<'_>) -> Result<(), ScriptError> {
        if matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::LBrace
        ) {
            let _ = lex.next_token();
            return self.skip_until_matching_rbrace(lex);
        }
        loop {
            match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                TokenKind::Semi | TokenKind::Eof => return Ok(()),
                TokenKind::LBrace => {
                    self.skip_until_matching_rbrace(lex)?;
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    fn skip_if_chain(&self, lex: &mut Lexer<'_>) -> Result<(), ScriptError> {
        loop {
            let _ = lex.next_token(); // 'if'
            self.expect(lex, TokenKind::LParen)?;
            self.skip_until_rparen(lex)?;
            self.skip_stmt_or_block(lex)?;
            if matches!(
                lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                TokenKind::Else
            ) {
                let _ = lex.next_token();
                if matches!(
                    lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                    TokenKind::If
                ) {
                    continue;
                }
                self.skip_stmt_or_block(lex)?;
            }
            return Ok(());
        }
    }

    // ---- Expression Evaluation (Precedence Climbing, Zero Async Recursion on Primary) ----

    async fn eval_expr(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        self.eval_or(lex, host).await
    }

    async fn eval_or(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut lhs = self.eval_and(lex, host).await?;
        while matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::OrOr
        ) {
            let _ = lex.next_token();
            let rhs = self.eval_and(lex, host).await?;
            lhs = ScriptVal::Bool(lhs.as_bool() || rhs.as_bool());
        }
        Ok(lhs)
    }

    async fn eval_and(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut lhs = self.eval_eq(lex, host).await?;
        while matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::AndAnd
        ) {
            let _ = lex.next_token();
            let rhs = self.eval_eq(lex, host).await?;
            lhs = ScriptVal::Bool(lhs.as_bool() && rhs.as_bool());
        }
        Ok(lhs)
    }

    async fn eval_eq(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut lhs = self.eval_cmp(lex, host).await?;
        loop {
            let kind = lex.peek().map_err(ScriptError::SyntaxError)?.kind;
            match kind {
                TokenKind::Eq | TokenKind::Neq => {
                    let _ = lex.next_token();
                    let rhs = self.eval_cmp(lex, host).await?;
                    let eq = lhs == rhs;
                    lhs = ScriptVal::Bool(if matches!(kind, TokenKind::Eq) { eq } else { !eq });
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    async fn eval_cmp(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut lhs = self.eval_add(lex, host).await?;
        loop {
            let kind = lex.peek().map_err(ScriptError::SyntaxError)?.kind;
            match kind {
                TokenKind::Lt | TokenKind::Le | TokenKind::Gt | TokenKind::Ge => {
                    let _ = lex.next_token();
                    let rhs = self.eval_add(lex, host).await?;
                    let a = lhs.as_i32();
                    let b = rhs.as_i32();
                    lhs = ScriptVal::Bool(match kind {
                        TokenKind::Lt => a < b,
                        TokenKind::Le => a <= b,
                        TokenKind::Gt => a > b,
                        TokenKind::Ge => a >= b,
                        _ => false,
                    });
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    async fn eval_add(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut lhs = self.eval_mul(lex, host).await?;
        loop {
            let kind = lex.peek().map_err(ScriptError::SyntaxError)?.kind;
            match kind {
                TokenKind::Plus => {
                    let _ = lex.next_token();
                    let rhs = self.eval_mul(lex, host).await?;
                    lhs = Self::add_vals(&lhs, &rhs);
                }
                TokenKind::Minus => {
                    let _ = lex.next_token();
                    let rhs = self.eval_mul(lex, host).await?;
                    lhs = ScriptVal::Int(lhs.as_i32().wrapping_sub(rhs.as_i32()));
                }
                TokenKind::BitOr => {
                    let _ = lex.next_token();
                    let rhs = self.eval_mul(lex, host).await?;
                    lhs = ScriptVal::Int(lhs.as_i32() | rhs.as_i32());
                }
                TokenKind::BitXor => {
                    let _ = lex.next_token();
                    let rhs = self.eval_mul(lex, host).await?;
                    lhs = ScriptVal::Int(lhs.as_i32() ^ rhs.as_i32());
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    async fn eval_mul(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut lhs = self.eval_unary(lex, host).await?;
        loop {
            let kind = lex.peek().map_err(ScriptError::SyntaxError)?.kind;
            match kind {
                TokenKind::Star => {
                    let _ = lex.next_token();
                    let rhs = self.eval_unary(lex, host).await?;
                    lhs = ScriptVal::Int(lhs.as_i32().wrapping_mul(rhs.as_i32()));
                }
                TokenKind::Slash => {
                    let _ = lex.next_token();
                    let rhs = self.eval_unary(lex, host).await?;
                    let d = rhs.as_i32();
                    lhs = ScriptVal::Int(if d == 0 { 0 } else { lhs.as_i32().wrapping_div(d) });
                }
                TokenKind::Percent => {
                    let _ = lex.next_token();
                    let rhs = self.eval_unary(lex, host).await?;
                    let d = rhs.as_i32();
                    lhs = ScriptVal::Int(if d == 0 { 0 } else { lhs.as_i32().wrapping_rem(d) });
                }
                TokenKind::BitAnd => {
                    let _ = lex.next_token();
                    let rhs = self.eval_unary(lex, host).await?;
                    lhs = ScriptVal::Int(lhs.as_i32() & rhs.as_i32());
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    async fn eval_unary(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut neg_count: u8 = 0;
        let mut not_count: u8 = 0;
        loop {
            match lex.peek().map_err(ScriptError::SyntaxError)?.kind {
                TokenKind::Minus => {
                    let _ = lex.next_token();
                    neg_count = neg_count.wrapping_add(1);
                }
                TokenKind::Bang => {
                    let _ = lex.next_token();
                    not_count = not_count.wrapping_add(1);
                }
                _ => break,
            }
        }
        let mut val = self.eval_primary(lex, host).await?;
        if neg_count % 2 == 1 {
            val = ScriptVal::Int(val.as_i32().wrapping_neg());
        }
        if not_count > 0 {
            let b = val.as_bool();
            val = ScriptVal::Bool(if not_count % 2 == 1 { !b } else { b });
        }
        Ok(val)
    }

    async fn eval_primary(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let tok = lex.next_token().map_err(ScriptError::SyntaxError)?;
        match tok.kind {
            TokenKind::Int(n) => Ok(ScriptVal::Int(n)),
            TokenKind::True => Ok(ScriptVal::Bool(true)),
            TokenKind::False => Ok(ScriptVal::Bool(false)),
            TokenKind::Null => Ok(ScriptVal::Null),
            TokenKind::Str(s) => Ok(ScriptVal::Str(s)),
            TokenKind::LParen => {
                // Evaluate parenthesized expression without async recursion (1-level arithmetic)
                let val = self.eval_paren_inner(lex, host).await?;
                self.expect(lex, TokenKind::RParen)?;
                Ok(val)
            }
            TokenKind::Ident(id) => {
                // Member call: `obj.method(...)`
                if matches!(
                    lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                    TokenKind::Dot
                ) {
                    let _ = lex.next_token();
                    let method = match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                        TokenKind::Ident(m) => m,
                        _ => return Err(ScriptError::SyntaxError(lex.line())),
                    };
                    self.expect(lex, TokenKind::LParen)?;
                    let args = self.parse_call_args(lex, host).await?;
                    return self
                        .dispatch_member_call(id.as_str(), method.as_str(), &args, host)
                        .await;
                }
                // Free builtin call: `delay(...)`, `print(...)`, `println(...)`
                if matches!(
                    lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                    TokenKind::LParen
                ) {
                    let _ = lex.next_token();
                    let args = self.parse_call_args(lex, host).await?;
                    return self.dispatch_free_call(id.as_str(), &args, host).await;
                }
                // Variable lookup
                self.lookup_var(id.as_str())
                    .cloned()
                    .ok_or(ScriptError::UndefinedVar(tok.line))
            }
            _ => Err(ScriptError::SyntaxError(tok.line)),
        }
    }

    async fn eval_paren_inner(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut lhs = self.eval_simple_atom(lex, host).await?;
        loop {
            let kind = lex.peek().map_err(ScriptError::SyntaxError)?.kind;
            match kind {
                TokenKind::Plus
                | TokenKind::Minus
                | TokenKind::Star
                | TokenKind::Slash
                | TokenKind::Percent
                | TokenKind::Eq
                | TokenKind::Neq
                | TokenKind::Lt
                | TokenKind::Le
                | TokenKind::Gt
                | TokenKind::Ge
                | TokenKind::AndAnd
                | TokenKind::OrOr => {
                    let _ = lex.next_token();
                    let rhs = self.eval_simple_atom(lex, host).await?;
                    lhs = match kind {
                        TokenKind::Plus => Self::add_vals(&lhs, &rhs),
                        TokenKind::Minus => ScriptVal::Int(lhs.as_i32().wrapping_sub(rhs.as_i32())),
                        TokenKind::Star => ScriptVal::Int(lhs.as_i32().wrapping_mul(rhs.as_i32())),
                        TokenKind::Slash => {
                            let d = rhs.as_i32();
                            ScriptVal::Int(if d == 0 { 0 } else { lhs.as_i32().wrapping_div(d) })
                        }
                        TokenKind::Percent => {
                            let d = rhs.as_i32();
                            ScriptVal::Int(if d == 0 { 0 } else { lhs.as_i32().wrapping_rem(d) })
                        }
                        TokenKind::Eq => ScriptVal::Bool(lhs == rhs),
                        TokenKind::Neq => ScriptVal::Bool(lhs != rhs),
                        TokenKind::Lt => ScriptVal::Bool(lhs.as_i32() < rhs.as_i32()),
                        TokenKind::Le => ScriptVal::Bool(lhs.as_i32() <= rhs.as_i32()),
                        TokenKind::Gt => ScriptVal::Bool(lhs.as_i32() > rhs.as_i32()),
                        TokenKind::Ge => ScriptVal::Bool(lhs.as_i32() >= rhs.as_i32()),
                        TokenKind::AndAnd => ScriptVal::Bool(lhs.as_bool() && rhs.as_bool()),
                        TokenKind::OrOr => ScriptVal::Bool(lhs.as_bool() || rhs.as_bool()),
                        _ => lhs,
                    };
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    async fn eval_simple_atom(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        let mut neg = false;
        let mut not = false;
        if matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::Minus
        ) {
            let _ = lex.next_token();
            neg = true;
        } else if matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::Bang
        ) {
            let _ = lex.next_token();
            not = true;
        }
        let tok = lex.next_token().map_err(ScriptError::SyntaxError)?;
        let mut val = match tok.kind {
            TokenKind::Int(n) => ScriptVal::Int(n),
            TokenKind::True => ScriptVal::Bool(true),
            TokenKind::False => ScriptVal::Bool(false),
            TokenKind::Null => ScriptVal::Null,
            TokenKind::Str(s) => ScriptVal::Str(s),
            TokenKind::Ident(id) => {
                if matches!(
                    lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                    TokenKind::Dot
                ) {
                    let _ = lex.next_token();
                    let method = match lex.next_token().map_err(ScriptError::SyntaxError)?.kind {
                        TokenKind::Ident(m) => m,
                        _ => return Err(ScriptError::SyntaxError(lex.line())),
                    };
                    self.expect(lex, TokenKind::LParen)?;
                    let args = self.parse_simple_args(lex)?;
                    self.dispatch_member_call(id.as_str(), method.as_str(), &args, host)
                        .await?
                } else {
                    self.lookup_var(id.as_str())
                        .cloned()
                        .ok_or(ScriptError::UndefinedVar(tok.line))?
                }
            }
            _ => return Err(ScriptError::SyntaxError(tok.line)),
        };
        if neg {
            val = ScriptVal::Int(val.as_i32().wrapping_neg());
        }
        if not {
            val = ScriptVal::Bool(!val.as_bool());
        }
        Ok(val)
    }

    /// Parses comma-separated call arguments without async recursion.
    async fn parse_call_args(
        &mut self,
        lex: &mut Lexer<'_>,
        host: &mut impl ScriptHost,
    ) -> Result<Vec<ScriptVal, MAX_ARGS>, ScriptError> {
        let mut args: Vec<ScriptVal, MAX_ARGS> = Vec::new();
        while !matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::RParen | TokenKind::Eof
        ) {
            let val = self.eval_paren_inner(lex, host).await?;
            let _ = args.push(val);
            if matches!(
                lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                TokenKind::Comma
            ) {
                let _ = lex.next_token();
            } else {
                break;
            }
        }
        self.expect(lex, TokenKind::RParen)?;
        Ok(args)
    }

    fn parse_simple_args(&self, lex: &mut Lexer<'_>) -> Result<Vec<ScriptVal, MAX_ARGS>, ScriptError> {
        let mut args: Vec<ScriptVal, MAX_ARGS> = Vec::new();
        while !matches!(
            lex.peek().map_err(ScriptError::SyntaxError)?.kind,
            TokenKind::RParen | TokenKind::Eof
        ) {
            let tok = lex.next_token().map_err(ScriptError::SyntaxError)?;
            let val = match tok.kind {
                TokenKind::Int(n) => ScriptVal::Int(n),
                TokenKind::True => ScriptVal::Bool(true),
                TokenKind::False => ScriptVal::Bool(false),
                TokenKind::Null => ScriptVal::Null,
                TokenKind::Str(s) => ScriptVal::Str(s),
                TokenKind::Ident(id) => self
                    .lookup_var(id.as_str())
                    .cloned()
                    .ok_or(ScriptError::UndefinedVar(tok.line))?,
                _ => return Err(ScriptError::SyntaxError(tok.line)),
            };
            let _ = args.push(val);
            if matches!(
                lex.peek().map_err(ScriptError::SyntaxError)?.kind,
                TokenKind::Comma
            ) {
                let _ = lex.next_token();
            } else {
                break;
            }
        }
        self.expect(lex, TokenKind::RParen)?;
        Ok(args)
    }

    fn add_vals(lhs: &ScriptVal, rhs: &ScriptVal) -> ScriptVal {
        if matches!(lhs, ScriptVal::Str(_)) || matches!(rhs, ScriptVal::Str(_)) {
            let mut s = lhs.to_str64();
            let r = rhs.to_str64();
            for ch in r.chars() {
                if s.push(ch).is_err() {
                    break;
                }
            }
            ScriptVal::Str(s)
        } else {
            ScriptVal::Int(lhs.as_i32().wrapping_add(rhs.as_i32()))
        }
    }

    // ---- Built-in Bruce-Compatible Hardware & UI API Dispatch ----

    async fn dispatch_free_call(
        &mut self,
        name: &str,
        args: &[ScriptVal],
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        match name {
            "delay" => {
                let ms = args.first().map(|v| v.as_i32().max(0) as u32).unwrap_or(0);
                host.delay_ms(ms).await;
                Ok(ScriptVal::Null)
            }
            "print" | "println" => {
                let msg = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                host.print(msg.as_str(), name == "println").await;
                Ok(ScriptVal::Null)
            }
            _ => Err(ScriptError::UnsupportedCall),
        }
    }

    async fn dispatch_member_call(
        &mut self,
        obj: &str,
        method: &str,
        args: &[ScriptVal],
        host: &mut impl ScriptHost,
    ) -> Result<ScriptVal, ScriptError> {
        match (obj, method) {
            ("display", "clear") => {
                host.display_clear().await;
                Ok(ScriptVal::Null)
            }
            ("display", "text") => {
                let x = args.first().map(|v| v.as_i32() as i16).unwrap_or(0);
                let y = args.get(1).map(|v| v.as_i32() as i16).unwrap_or(0);
                let s = args
                    .get(2)
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                host.display_text(x, y, s.as_str()).await;
                Ok(ScriptVal::Null)
            }
            ("display", "rect") => {
                let x = args.first().map(|v| v.as_i32() as i16).unwrap_or(0);
                let y = args.get(1).map(|v| v.as_i32() as i16).unwrap_or(0);
                let w = args.get(2).map(|v| v.as_i32().max(0) as u16).unwrap_or(0);
                let h = args.get(3).map(|v| v.as_i32().max(0) as u16).unwrap_or(0);
                host.display_rect(x, y, w, h).await;
                Ok(ScriptVal::Null)
            }
            ("input", "read") => {
                let ev = host.input_read().await;
                let mut s: String<64> = String::new();
                let _ = s.push_str(ev.as_str());
                Ok(ScriptVal::Str(s))
            }
            ("input", "wait") => {
                let ev = host.input_wait().await;
                let mut s: String<64> = String::new();
                let _ = s.push_str(ev.as_str());
                Ok(ScriptVal::Str(s))
            }
            ("led", "set") => {
                let r = args.first().map(|v| v.as_i32().clamp(0, 255) as u8).unwrap_or(0);
                let g = args.get(1).map(|v| v.as_i32().clamp(0, 255) as u8).unwrap_or(0);
                let b = args.get(2).map(|v| v.as_i32().clamp(0, 255) as u8).unwrap_or(0);
                host.led_set(r, g, b).await;
                Ok(ScriptVal::Null)
            }
            ("led", "off") => {
                host.led_off().await;
                Ok(ScriptVal::Null)
            }
            ("wifi", "deauth") => {
                let bssid_str = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                let Some(bssid) = parse_bssid_str(bssid_str.as_str()) else {
                    return Err(ScriptError::InvalidArg);
                };
                let ch = args.get(1).map(|v| v.as_i32().clamp(1, 14) as u8).unwrap_or(1);
                let ms = args.get(2).map(|v| v.as_i32().max(50) as u32).unwrap_or(500);
                host.wifi_deauth(bssid, ch, ms).await;
                Ok(ScriptVal::Null)
            }
            ("wifi", "beaconSpam") => {
                let ms = args.first().map(|v| v.as_i32().max(50) as u32).unwrap_or(1000);
                host.wifi_beacon_spam(ms).await;
                Ok(ScriptVal::Null)
            }
            ("wifi", "scan") => {
                let count = host.wifi_scan().await;
                Ok(ScriptVal::Int(count))
            }
            ("subghz", "tx") => {
                let freq = args.first().map(|v| v.as_i32()).unwrap_or(433);
                let proto = args
                    .get(1)
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                let code = args.get(2).map(|v| v.as_i32() as u32 as u64).unwrap_or(0);
                let bits = args.get(3).map(|v| v.as_i32().clamp(8, 64) as u8).unwrap_or(24);
                host.subghz_tx(freq, proto.as_str(), code, bits).await;
                Ok(ScriptVal::Null)
            }
            ("ir", "tx") => {
                let proto = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                let addr = args.get(1).map(|v| v.as_i32() as u16).unwrap_or(0);
                let cmd = args.get(2).map(|v| v.as_i32() as u8).unwrap_or(0);
                host.ir_tx(proto.as_str(), addr, cmd).await;
                Ok(ScriptVal::Null)
            }
            ("nfc", "emulate") => {
                let uid_str = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                let uid = parse_hex_uid(uid_str.as_str());
                host.nfc_emulate(uid.as_slice()).await;
                Ok(ScriptVal::Null)
            }
            ("badusb", "string") => {
                let s = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                host.badusb_string(s.as_str()).await;
                Ok(ScriptVal::Null)
            }
            ("badusb", "key") => {
                let s = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                host.badusb_key(s.as_str()).await;
                Ok(ScriptVal::Null)
            }
            ("storage", "read") => {
                let path = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                let data = host.storage_read(path.as_str()).await;
                Ok(ScriptVal::Str(data))
            }
            ("storage", "write") => {
                let path = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                let data = args
                    .get(1)
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                let ok = host.storage_write(path.as_str(), data.as_str()).await;
                Ok(ScriptVal::Bool(ok))
            }
            ("audio", "tone") => {
                let freq = args
                    .first()
                    .map(|v| v.as_i32().clamp(100, 12_000) as u16)
                    .unwrap_or(440);
                let ms = args
                    .get(1)
                    .map(|v| v.as_i32().clamp(20, 5000) as u32)
                    .unwrap_or(200);
                host.audio_tone(freq, ms).await;
                Ok(ScriptVal::Null)
            }
            ("audio", "rtttl") => {
                let s = args
                    .first()
                    .map(|v| v.to_str64())
                    .unwrap_or_default();
                host.audio_rtttl(s.as_str()).await;
                Ok(ScriptVal::Null)
            }
            _ => Err(ScriptError::UnsupportedCall),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::script::api::{ScriptInput, split_ether_storage_path};
    use core::{
        future::Future,
        pin::Pin,
        task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
    };

    fn block_on<F: Future>(mut fut: F) -> F::Output {
        fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(core::ptr::null(), &VTABLE)
        }
        fn noop(_: *const ()) {}
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        let waker = unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        let mut fut = unsafe { Pin::new_unchecked(&mut fut) };
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    struct MockHost {
        logs: Vec<String<64>, 16>,
        delays_ms: u32,
        led_rgb: (u8, u8, u8),
        wifi_deauths: u8,
        wifi_beacons: u8,
        subghz_txs: u8,
        ir_txs: u8,
        nfc_uids: u8,
        badusb_strings: u8,
        badusb_keys: u8,
        audio_tones: u8,
        stored_file: String<64>,
        yields: u32,
    }

    impl MockHost {
        fn new() -> Self {
            Self {
                logs: Vec::new(),
                delays_ms: 0,
                led_rgb: (0, 0, 0),
                wifi_deauths: 0,
                wifi_beacons: 0,
                subghz_txs: 0,
                ir_txs: 0,
                nfc_uids: 0,
                badusb_strings: 0,
                badusb_keys: 0,
                audio_tones: 0,
                stored_file: String::new(),
                yields: 0,
            }
        }
    }

    impl ScriptHost for MockHost {
        async fn delay_ms(&mut self, ms: u32) {
            self.delays_ms += ms;
        }
        async fn print(&mut self, msg: &str, _newline: bool) {
            let mut s: String<64> = String::new();
            let _ = s.push_str(msg);
            let _ = self.logs.push(s);
        }
        async fn display_clear(&mut self) {}
        async fn display_text(&mut self, _x: i16, _y: i16, _text: &str) {}
        async fn display_rect(&mut self, _x: i16, _y: i16, _w: u16, _h: u16) {}
        async fn input_read(&mut self) -> ScriptInput {
            ScriptInput::None
        }
        async fn input_wait(&mut self) -> ScriptInput {
            ScriptInput::Select
        }
        async fn led_set(&mut self, r: u8, g: u8, b: u8) {
            self.led_rgb = (r, g, b);
        }
        async fn led_off(&mut self) {
            self.led_rgb = (0, 0, 0);
        }
        async fn wifi_deauth(&mut self, _bssid: [u8; 6], _ch: u8, _ms: u32) {
            self.wifi_deauths += 1;
        }
        async fn wifi_beacon_spam(&mut self, _ms: u32) {
            self.wifi_beacons += 1;
        }
        async fn wifi_scan(&mut self) -> i32 {
            7
        }
        async fn subghz_tx(&mut self, _freq_mhz: i32, _proto: &str, _code: u64, _bits: u8) {
            self.subghz_txs += 1;
        }
        async fn ir_tx(&mut self, _proto: &str, _addr: u16, _cmd: u8) {
            self.ir_txs += 1;
        }
        async fn nfc_emulate(&mut self, uid: &[u8]) {
            if !uid.is_empty() {
                self.nfc_uids += 1;
            }
        }
        async fn badusb_string(&mut self, _text: &str) {
            self.badusb_strings += 1;
        }
        async fn badusb_key(&mut self, _key: &str) {
            self.badusb_keys += 1;
        }
        async fn storage_read(&mut self, path: &str) -> String<64> {
            if split_ether_storage_path(path).is_some() {
                self.stored_file.clone()
            } else {
                String::new()
            }
        }
        async fn storage_write(&mut self, path: &str, data: &str) -> bool {
            if split_ether_storage_path(path).is_some() {
                self.stored_file.clear();
                let _ = self.stored_file.push_str(data);
                true
            } else {
                false
            }
        }
        async fn audio_tone(&mut self, _freq_hz: u16, _ms: u32) {
            self.audio_tones += 1;
        }
        async fn audio_rtttl(&mut self, _rtttl: &str) {}
        fn check_abort(&mut self) -> bool {
            false
        }
        async fn yield_step(&mut self) {
            self.yields += 1;
        }
    }

    #[test]
    fn script_vm_evaluates_vars_loops_conditionals_and_functions() {
        let src = r#"
            // Arithmetic, conditionals, loops, and functions
            const base = 10;
            let sum = 0;
            function addMul(a, b) {
                return a + b * 2;
            }
            for (let i = 1; i <= 5; i++) {
                if (i == 3) {
                    continue;
                }
                sum += i;
            }
            let r = addMul(base, sum);
            /* sum = 1+2+4+5 = 12; addMul(10, 12) = 34 */
            println("RES=" + r);
        "#;
        let mut vm = ScriptVm::new();
        let mut host = MockHost::new();
        block_on(vm.run(src, &mut host)).expect("script should succeed");
        assert_eq!(vm.get_var_for_test("sum"), Some(&ScriptVal::Int(12)));
        assert_eq!(vm.get_var_for_test("r"), Some(&ScriptVal::Int(34)));
        assert_eq!(host.logs.len(), 1);
        assert_eq!(host.logs[0].as_str(), "RES=34");
    }

    #[test]
    fn script_vm_protects_against_infinite_loops_with_step_limit() {
        let src = r#"
            let x = 0;
            while (true) {
                x++;
            }
        "#;
        let mut vm = ScriptVm::new();
        vm.set_max_steps(300);
        let mut host = MockHost::new();
        let err = block_on(vm.run(src, &mut host)).unwrap_err();
        assert_eq!(err, ScriptError::StepLimitExceeded);
        assert!(host.yields >= 4);
    }

    #[test]
    fn script_vm_dispatches_hardware_apis_and_confines_storage_paths() {
        let src = r#"
            led.set(10, 20, 30);
            delay(150);
            let aps = wifi.scan();
            wifi.deauth("AA:BB:CC:DD:EE:FF", 6, 200);
            wifi.beaconSpam(100);
            subghz.tx(433, "Princeton", 0x123456, 24);
            ir.tx("Samsung32", 0x07, 0x02);
            nfc.emulate("04A1B2C3");
            badusb.string("hello");
            badusb.key("ENTER");
            audio.tone(880, 100);
            let bad = storage.write("/etc/PASSWD", "nope");
            let ok = storage.write("/ether/scripts/OUT.TXT", "OK42");
            let rd = storage.read("/ether/scripts/OUT.TXT");
            println("APS=" + aps + " RD=" + rd);
        "#;
        let mut vm = ScriptVm::new();
        let mut host = MockHost::new();
        block_on(vm.run(src, &mut host)).expect("hardware script should succeed");
        assert_eq!(host.led_rgb, (10, 20, 30));
        assert_eq!(host.delays_ms, 150);
        assert_eq!(host.wifi_deauths, 1);
        assert_eq!(host.wifi_beacons, 1);
        assert_eq!(host.subghz_txs, 1);
        assert_eq!(host.ir_txs, 1);
        assert_eq!(host.nfc_uids, 1);
        assert_eq!(host.badusb_strings, 1);
        assert_eq!(host.badusb_keys, 1);
        assert_eq!(host.audio_tones, 1);
        assert_eq!(vm.get_var_for_test("bad"), Some(&ScriptVal::Bool(false)));
        assert_eq!(vm.get_var_for_test("ok"), Some(&ScriptVal::Bool(true)));
        assert_eq!(host.logs[0].as_str(), "APS=7 RD=OK42");
    }
}
