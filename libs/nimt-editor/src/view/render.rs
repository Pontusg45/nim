use super::*;

impl EditorView {
    // ---- rendering ----

    pub(super) fn line_runs(&self, line_start: usize, line_text: &str, pair: Option<(usize, usize)>) -> Vec<(Range<usize>, HighlightStyle)> {
        let len = line_text.len();
        let end = line_start + len;
        let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut last = 0;
        for s in &self.spans {
            if s.range.end <= line_start || s.range.start >= end {
                continue;
            }
            let a = s.range.start.max(line_start) - line_start;
            let b = s.range.end.min(end) - line_start;
            if a < last || a >= b {
                continue;
            }
            let color: Hsla = rgb(class_color(s.class)).into();
            out.push((a..b, HighlightStyle { color: Some(color), ..Default::default() }));
            last = b;
        }
        for p in pair.into_iter().flat_map(|(a, b)| [a, b]) {
            if p >= line_start && p < end {
                out = editing::overlay_runs(out, p - line_start..p - line_start + 1, |s| HighlightStyle {
                    background_color: Some(rgba(theme::p().find_selection_a).into()),
                    ..s.cloned().unwrap_or_default()
                });
            }
        }
        for (r, style) in self.underlines(line_start, line_text) {
            out = editing::overlay_runs(out, r, |s| HighlightStyle {
                underline: style.underline,
                ..s.cloned().unwrap_or_default()
            });
        }
        if let Some(f) = &self.find {
            let cur = self.selection();
            for m in find::in_range(&f.matches, line_start..end) {
                let color = if *m == cur { theme::p().find_current_a } else { theme::p().find_match_a };
                out = editing::overlay_runs(
                    out,
                    m.start.max(line_start) - line_start..m.end.min(end) - line_start,
                    |s| HighlightStyle { background_color: Some(rgba(color).into()), ..s.cloned().unwrap_or_default() },
                );
            }
        }
        out
    }

    /// Bracket pair around the cursor, from the incremental tree.
    pub(super) fn bracket_pair(&self) -> Option<(usize, usize)> {
        let tree = self.syntax.as_ref()?.tree()?;
        editing::matching_bracket(tree, self.buffer.len(), self.cursor)
    }

    pub(super) fn bar_button(label: &'static str, on: bool) -> gpui::Div {
        div()
            .px_2()
            .border_1()
            .border_color(rgb(if on { theme::p().accent } else { theme::p().border }))
            .text_color(rgb(theme::p().accent))
            .hover(|s| s.bg(rgb(theme::p().hover)))
            .child(label)
    }

    pub(super) fn render_travel_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let st = self.travel.as_ref()?;
        let rev = &st.travel.rev;
        let first = rev.message.lines().next().unwrap_or("");
        let pos = if st.travel.anchor.is_some() {
            format!(" ({}/{})", st.travel.idx + 1, st.travel.entries.len())
        } else {
            String::new()
        };
        let head = format!(
            "{} \u{b7} {} \u{b7} {} \u{b7} {first}{pos}",
            &rev.change.short()[..8],
            rev.author,
            blame::format_date(rev.timestamp)
        );
        let missing = st.note.as_deref() == Some(NOT_IN_FILE);
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(26.))
                .bg(rgb(theme::p().banner_bg))
                .border_b_1()
                .border_color(rgb(theme::p().banner_border))
                .text_size(px(12.))
                .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(SharedString::from(head)))
                .children(st.note.clone().map(|n| div().text_color(rgb(theme::p().yellow)).child(SharedString::from(n))))
                .child(Self::bar_button("\u{2039} older", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.step_revision(1, cx)),
                ))
                .child(Self::bar_button("newer \u{203a}", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.step_revision(-1, cx)),
                ))
                .child(Self::bar_button("Diff with previous", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.diff_with_previous(cx)),
                ))
                .child(Self::bar_button("Restore this statement", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.request_restore(false, cx)),
                ))
                .when(missing, |d| {
                    d.child(Self::bar_button("Insert at original position", false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.request_restore(true, cx)),
                    ))
                }),
        )
    }

    pub(super) fn render_external_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(26.))
            .bg(rgb(theme::p().banner_bg))
            .border_b_1()
            .border_color(rgb(theme::p().banner_border))
            .text_size(px(12.))
            .child(div().flex_1().child("Changed on disk"))
            .child(Self::bar_button("Reload", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.reload_from_disk(cx)),
            ))
            .child(Self::bar_button("Keep mine", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.keep_mine(cx)),
            ))
    }

    pub(super) fn render_find_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let f = self.find.as_ref().expect("find bar open");
        let sel = self.selection();
        let count = match find::current(&f.matches, &sel) {
            Some(i) => format!("{}/{}", i + 1, f.matches.len()),
            None if f.query.is_empty() => String::new(),
            None if f.matches.is_empty() => "no results".to_string(),
            None => format!("{}", f.matches.len()),
        };
        let field = |text: &str, hint: &'static str, active: bool, replace: bool| {
            div()
                .flex_1()
                .min_w_0()
                .px_1()
                .border_1()
                .border_color(rgb(if active { theme::p().accent } else { theme::p().border }))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(rgb(if text.is_empty() { theme::p().dim } else { theme::p().fg }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        if let Some(f) = &mut this.find {
                            f.in_replace = replace;
                        }
                        window.focus(&this.find_focus);
                        cx.notify();
                    }),
                )
                .child(SharedString::from(if text.is_empty() { hint.to_string() } else { text.to_string() }))
        };
        let focused = self.find_focus.is_focused(window);
        div()
            .key_context("FindBar")
            .track_focus(&self.find_focus)
            .on_key_down(cx.listener(Self::find_key))
            .on_action(cx.listener(Self::find_enter))
            .on_action(cx.listener(Self::find_enter_prev))
            .on_action(cx.listener(Self::find_tab))
            .on_action(cx.listener(Self::find_backspace))
            .on_action(cx.listener(Self::close_find))
            .on_action(cx.listener(Self::find_replace_all))
            .on_action(cx.listener(Self::find_toggle_case))
            .on_action(cx.listener(Self::find_paste))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(28.))
            .bg(rgb(theme::p().panel))
            .border_b_1()
            .border_color(rgb(if focused { theme::p().border } else { theme::p().line }))
            .text_size(px(12.))
            .child(field(&f.query, "Find", !f.in_replace, false))
            .child(field(&f.replace, "Replace", f.in_replace, true))
            .child(div().w(px(64.)).flex_none().text_color(rgb(theme::p().dim)).child(SharedString::from(count)))
            .child(Self::bar_button("Aa", f.case_sensitive).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_case(cx)),
            ))
            .child(Self::bar_button("Replace", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.replace_one(cx)),
            ))
            .child(Self::bar_button("All", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.replace_all(cx)),
            ))
    }

    pub(super) fn render_row(&self, row: usize, adv: Pixels, pair: Option<(usize, usize)>, sels: &Selections, cx: &mut Context<Self>) -> impl IntoElement {
        let (ix, mut seg, indent, last) = if self.wrap_active { self.wrap.row(row) } else { (row, 0..0, 0, true) };
        let text = self.buffer.line(ix);
        let start = self.buffer.offset_at(ix, 0);
        if !self.wrap_active
            || seg.end > text.len()
            || !text.is_char_boundary(seg.start)
            || !text.is_char_boundary(seg.end)
        {
            seg = 0..text.len();
        }
        let first = seg.start == 0;
        let geom = RowGeom { line: ix, seg: seg.clone(), indent, last };
        let (row_start, row_end) = (start + seg.start, start + seg.end);
        let col_of =
            |off: usize| indent + text[seg.start..off.saturating_sub(start).clamp(seg.start, seg.end)].chars().count();

        let bar = self
            .marks
            .iter()
            .find(|m| m.line == ix)
            .map(|m| match m.kind {
                MarkKind::Added => theme::p().added,
                MarkKind::Modified => theme::p().modified,
                MarkKind::Deleted => theme::p().deleted,
            });

        let near = sels.in_range(row_start, row_end);
        let mut sel_rects = Vec::new();
        for sel in near {
            let reaches = if last { sel.start() <= row_end } else { sel.start() < row_end };
            if !sel.is_empty() && reaches && sel.end() > row_start {
                let a = col_of(sel.start().max(row_start));
                let mut b = col_of(sel.end().min(row_end));
                if last && sel.end() > row_end {
                    b += 1; // covers the newline
                }
                sel_rects.push((a, b));
            }
        }
        let cursors: Vec<(usize, bool)> = near
            .iter()
            .filter(|s| s.head >= row_start && if last { s.head <= row_end } else { s.head < row_end })
            .map(|s| (col_of(s.head), s.head == self.cursor && s.anchor == self.anchor))
            .collect();

        let runs: Vec<(Range<usize>, HighlightStyle)> = self
            .line_runs(start, &text, pair)
            .into_iter()
            .filter_map(|(r, st)| {
                let (a, b) = (r.start.max(seg.start), r.end.min(seg.end));
                (a < b).then(|| (a - seg.start..b - seg.start, st))
            })
            .collect();
        let mut row = div()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_row()
            .h(px(line_height()))
            .w_full()
            .on_mouse_down(MouseButton::Left, {
                let g = geom.clone();
                cx.listener(move |this, e, w, cx| this.mouse_down(&g, adv, e, w, cx))
            })
            .on_mouse_move(cx.listener(move |this, e, _, cx| this.mouse_move(&geom, adv, e, cx)))
            .when(self.travel.as_ref().and_then(|t| t.hl.as_ref()).is_some_and(|r| r.contains(&ix)), |d| {
                d.bg(rgba(theme::p().find_match_a))
            })
            .child(div().flex_none().w(px(BAR_W)).h_full().bg(rgb(bar.unwrap_or(theme::p().bg))))
            .child(
                div()
                    .flex_none()
                    .w(px(num_w()))
                    .h_full()
                    .pr_2()
                    .flex()
                    .justify_end()
                    .text_color(rgb(theme::p().gutter_text))
                    .child(if first { format!("{}", ix + 1) } else { String::new() }),
            );
        if self.blame_on {
            let cell = if first { self.blame_cells.get(ix).and_then(|c| c.as_ref()) } else { None };
            let uncommitted = cell.is_some_and(|c| c.change.is_none());
            let clickable = cell.is_some_and(|c| c.change.is_some());
            let color = if uncommitted { theme::p().modified } else { theme::p().dim };
            row = row.child(
                div()
                    .flex_none()
                    .w(px(blame_w()))
                    .h_full()
                    .pr_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px((font_size() - 2.).max(8.)))
                    .text_color(rgb(color))
                    .when(clickable, |d| {
                        d.hover(|s| s.bg(rgb(theme::p().hover)).text_color(rgb(theme::p().accent))).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.blame_click(ix, cx)
                            }),
                        )
                    })
                    .child(SharedString::from(cell.map(|c| c.label.clone()).unwrap_or_default())),
            );
        }
        if let Some(color) = first.then(|| self.gutter_dot(start, start + text.len())).flatten() {
            row = row.child(
                div()
                    .absolute()
                    .left(px(BAR_W + 1.))
                    .top(px((line_height() - 6.) / 2.))
                    .size(px(6.))
                    .rounded_full()
                    .bg(rgb(color)),
            );
        }
        for (a, b) in sel_rects {
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(self.text_left()) + adv * a as f32)
                    .w(adv * (b - a) as f32)
                    .h(px(line_height()))
                    .bg(rgba(theme::p().selection_a)),
            );
        }
        if seg.start < seg.end {
            row = row.child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .when(indent > 0, |d| d.ml(adv * indent as f32))
                    .child(StyledText::new(text[seg.clone()].to_string()).with_highlights(runs)),
            );
        }
        let multi = sels.is_multi();
        for (c, primary) in cursors {
            // With several cursors the primary is the brighter one.
            let color = if primary || !multi { rgb(theme::p().cursor) } else { rgba(theme::p().cursor_other_a) };
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(self.text_left()) + adv * c as f32)
                    .w(px(2.))
                    .h(px(line_height()))
                    .bg(color),
            );
        }
        row
    }
}

impl EditorView {
    pub(super) fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_conflicts = !self.conflicts.read(cx).blocks().is_empty();
        let font = gpui::font(FONT);
        let font_id = window.text_system().resolve_font(&font);
        let adv = window
            .text_system()
            .em_advance(font_id, px(font_size()))
            .unwrap_or(px(8.4));
        self.adv_px = f32::from(adv);
        self.sync_wrap();

        let entity: Entity<EditorView> = cx.entity();
        let focus = self.focus_handle.clone();
        let count = if self.wrap_active { self.wrap.total_rows() } else { self.buffer.line_count() };
        let view_w = self.view_w.clone();
        let measure = cx.entity();
        let travel_bar = self.render_travel_bar(cx);
        let external_bar = self.external.is_some().then(|| self.render_external_bar(cx));
        let find_bar = self.find.is_some().then(|| self.render_find_bar(window, cx));

        div()
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_blame))
            .on_action(cx.listener(Self::toggle_soft_wrap))
            .on_action(cx.listener(Self::diff_with_head))
            .on_action(cx.listener(Self::older_revision))
            .on_action(cx.listener(Self::newer_revision))
            .on_action(cx.listener(Self::restore_action))
            .on_action(cx.listener(Self::insert_action))
            .on_action(cx.listener(Self::start_rename))
            .on_action(cx.listener(Self::cancel_rename))
            .on_action(cx.listener(Self::move_node_up))
            .on_action(cx.listener(Self::move_node_down))
            .on_action(cx.listener(Self::delete_node))
            .on_action(cx.listener(Self::extract_function))
            .on_action(cx.listener(Self::swap_prev))
            .on_action(cx.listener(Self::swap_next))
            .on_action(cx.listener(Self::select_siblings))
            .on_action(cx.listener(Self::duplicate_statement))
            .on_action(cx.listener(Self::goto_definition))
            .on_action(cx.listener(Self::hover_info))
            .on_action(cx.listener(Self::trigger_completion))
            .on_action(cx.listener(Self::expand_selection))
            .on_action(cx.listener(Self::shrink_selection))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::dedent))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::line_start))
            .on_action(cx.listener(Self::line_end))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::font_bigger))
            .on_action(cx.listener(Self::font_smaller))
            .on_action(cx.listener(Self::font_reset))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_prev))
            .on_action(cx.listener(Self::add_next_occurrence))
            .on_action(cx.listener(Self::select_all_occurrences))
            .on_action(cx.listener(Self::add_cursor_above))
            .on_action(cx.listener(Self::add_cursor_below))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(theme::p().bg))
            .text_color(rgb(theme::p().fg))
            .font_family(SharedString::from(FONT))
            .text_size(px(font_size()))
            .line_height(px(line_height()))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(travel_bar)
                    .children(external_bar)
                    .children(find_bar)
                    .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let w = f32::from(bounds.size.width);
                                if (view_w.get() - w).abs() > 0.5 {
                                    view_w.set(w);
                                    if settings::soft_wrap() {
                                        measure.update(cx, |_, cx| cx.notify());
                                    }
                                }
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, entity),
                                    cx,
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        uniform_list(
                            "lines",
                            count,
                            cx.processor(move |this, range: Range<usize>, _w, cx| {
                                this.ensure_spans(range.clone());
                                let pair = this.bracket_pair();
                                let sels = this.sels();
                                range
                                    .map(|ix| this.render_row(ix, adv, pair, &sels, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full(),
                    )
                    .children(self.render_lsp_popups(adv)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(SIDEBAR_W))
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(rgb(theme::p().line))
                    .bg(rgb(theme::p().panel))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .when(has_conflicts, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .h(gpui::relative(0.4))
                                .min_h_0()
                                .border_b_1()
                                .border_color(rgb(theme::p().line))
                                .child(self.conflicts.clone()),
                        )
                    })
                    .child(div().flex().flex_col().h(gpui::relative(0.3)).min_h_0().child(self.outline.clone()))
                    .children(self.changes.clone().map(|c| {
                        div()
                            .flex()
                            .flex_col()
                            .h(gpui::relative(0.3))
                            .min_h_0()
                            .border_t_1()
                            .border_color(rgb(theme::p().line))
                            .child(c)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .border_t_1()
                            .border_color(rgb(theme::p().line))
                            .child(self.history.clone()),
                    ),
            )
    }
}
