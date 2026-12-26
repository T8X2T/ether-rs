use super::*;

impl ScriptVm {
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

    pub(super) fn expect(&self, lex: &mut Lexer<'_>, expected: TokenKind) -> Result<(), ScriptError> {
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

}
