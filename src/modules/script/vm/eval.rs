use super::*;

impl ScriptVm {
    pub(super) async fn eval_expr(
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
    pub(super) async fn parse_call_args(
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

    pub(super) fn add_vals(lhs: &ScriptVal, rhs: &ScriptVal) -> ScriptVal {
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
