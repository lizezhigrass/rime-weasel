-- 万象拼音 · AI 中间缓存校对前端拦截器 (ai_buffer.lua)
-- 中文输入态下完整接管输入、预编辑/候选流、退格、空格查错、回车直出
-- 通过纯文件追加与后台独立 Python 守护进程 (ai_buffer_daemon.py) 通信 (<0.1ms，零阻塞)

local wanxiang = require("wanxiang/wanxiang")

local M = {}

local queue_path = nil
local state_path = nil
local last_state_check = 0
local cached_pass = false
local cached_has_buf = false
local cached_has_pend = false
local quote_double_open = false
local quote_single_open = false
local last_preedit_sig = ""

-- JSON 字符串转义（UTF-8 安全）
local function json_escape(s)
    if not s then return "" end
    s = tostring(s)
    s = s:gsub("\\", "\\\\")
    s = s:gsub('"', '\\"')
    s = s:gsub("\r", "\\r")
    s = s:gsub("\n", "\\n")
    s = s:gsub("\t", "\\t")
    return s
end

-- 追加一条 JSONL 指令到队列文件
local function send_event(obj_json)
    if not queue_path then
        queue_path = rime_api.get_user_data_dir() .. "/lua/ai_buffer_queue.jsonl"
    end
    local f = io.open(queue_path, "ab")
    if f then
        f:write(obj_json .. "\n")
        f:close()
    end
end

local function send_append(text, auto_check)
    if not text or text == "" then return end
    local flag = auto_check and "true" or "false"
    send_event('{"op":"append","text":"' .. json_escape(text) .. '","auto_check":' .. flag .. '}')
    -- Guard against refresh_state() reading stale buf=0 from disk during the
    -- ~25ms window before the daemon processes this append event.
    cached_has_buf = true
    last_state_check = os.clock()
end

local function send_preedit(text, cands, sel, page_no, has_next)
    local parts = {}
    local sig_parts = {}
    if cands then
        for i = 1, #cands do
            local item = cands[i]
            local ct = item.t or ""
            local cc = item.c or ""
            parts[#parts + 1] = '{"t":"' .. json_escape(ct) .. '","c":"' .. json_escape(cc) .. '"}'
            sig_parts[#sig_parts + 1] = ct .. "\31" .. cc
        end
    end
    local cands_json = "[" .. table.concat(parts, ",") .. "]"
    local pno = tonumber(page_no) or 0
    local hnext = has_next and "true" or "false"
    local sig = (text or "") .. "|" .. tostring(sel or 0) .. "|" .. tostring(pno) .. "|" .. hnext .. "|" .. table.concat(sig_parts, "\t")
    if sig == last_preedit_sig then return end
    last_preedit_sig = sig
    send_event('{"op":"preedit","text":"' .. json_escape(text or "") .. '","cands":' .. cands_json .. ',"sel":' .. tostring(sel or 0) .. ',"page":' .. tostring(pno) .. ',"has_next":' .. hnext .. '}')
end

-- 轻缓存读取守护进程写入的窗口排除/缓冲区状态（最多每 0.08s 读一次）
local function refresh_state()
    local now = os.clock()
    if now - last_state_check < 0.08 then
        return
    end
    last_state_check = now
    if not state_path then
        state_path = rime_api.get_user_data_dir() .. "/lua/ai_buffer_state.txt"
    end
    local f = io.open(state_path, "r")
    if not f then
        cached_pass = false
        cached_has_buf = false
        cached_has_pend = false
        return
    end
    local line = f:read("*l") or ""
    f:close()
    cached_pass = (line:match("pass=1") ~= nil)
    cached_has_buf = (line:match("buf=1") ~= nil)
    cached_has_pend = (line:match("pend=1") ~= nil)
end

-- 是否开启了 AI 缓存校对且处于中文模式
local function is_active(context)
    if not context then return false end
    if not context:get_option("ai_buffer") then return false end
    if context:get_option("ascii_mode") then return false end
    return true
end

-- 过滤不应拦截的特殊命令/统计输出
local function should_skip_text(text, raw_input)
    if not text or text == "" then return true end
    if text:match("^[※◉─]") then return true end
    if raw_input and (raw_input:sub(1, 1) == "/" or raw_input:sub(1, 1) == "`") then
        if raw_input == "/rtj" or raw_input == "/ztj" or raw_input == "/ytj"
           or raw_input == "/ntj" or raw_input == "/tj" or raw_input == "/tjql"
           or raw_input:match("^``") then
            return true
        end
    end
    return false
end

-- 复用 partial_commit.lua 的已确认前缀提取逻辑
local function confirmed_prefix(ctx)
    local segmentation = ctx.composition:toSegmentation()
    local segments = segmentation and segmentation:get_segments()
    if not segments or #segments == 0 then return "", 0 end

    local parts = {}
    for i = 1, #segments - 1 do
        local seg = segments[i]
        local cand = seg:get_selected_candidate()
        if cand then
            parts[#parts + 1] = cand.text
        elseif not seg:has_tag("phony") then
            parts[#parts + 1] = ctx.input:sub(seg._start + 1, seg._end)
        end
    end
    return table.concat(parts), segments[#segments]._start
end

-- 判断选中某个候选后是否正好消费完当前全部编码
local function completes_input(ctx, cand, seg)
    local input_len = #ctx.input
    if cand and type(cand._end) == "number" then
        return cand._end >= input_len
    end
    if seg and type(seg._end) == "number" then
        return seg._end >= input_len
    end
    return true
end

-- 标点与直接字符映射（触发查错的标点统一由 ai_buffer_config.json 的 sentence_end_chars 配置决定）
local PUNCT_MAP = {
    ["comma"]        = "，",
    ["period"]       = "。",
    ["question"]     = "？",
    ["exclam"]       = "！",
    ["semicolon"]    = "；",
    ["colon"]        = "：",
    ["backslash"]    = "、",
    ["less"]         = "《",
    ["greater"]      = "》",
    ["parenleft"]    = "（",
    ["parenright"]   = "）",
    ["bracketleft"]  = "【",
    ["bracketright"] = "】",
    ["braceleft"]    = "「",
    ["braceright"]   = "」",
    ["asciicircum"]  = "……",
    ["underscore"]   = "——",
    ["dollar"]       = "¥",
    ["minus"]        = "-",
    ["plus"]         = "+",
    ["equal"]        = "=",
    ["slash"]        = "/",
    ["asterisk"]     = "*",
    ["percent"]      = "%",
    ["at"]           = "@",
    ["numbersign"]   = "#",
    ["ampersand"]    = "&",
    ["asciitilde"]   = "~",
    ["bar"]          = "|",
}

local DIGIT_MAP = {
    ["1"] = 1, ["2"] = 2, ["3"] = 3, ["4"] = 4, ["5"] = 5,
    ["6"] = 6, ["7"] = 7, ["8"] = 8, ["9"] = 9, ["0"] = 10,
}

local DIRECT_DIGITS = {
    ["0"]="0", ["1"]="1", ["2"]="2", ["3"]="3", ["4"]="4",
    ["5"]="5", ["6"]="6", ["7"]="7", ["8"]="8", ["9"]="9",
}

local KP_MAP = {
    ["KP_0"]="0", ["KP_1"]="1", ["KP_2"]="2", ["KP_3"]="3", ["KP_4"]="4",
    ["KP_5"]="5", ["KP_6"]="6", ["KP_7"]="7", ["KP_8"]="8", ["KP_9"]="9",
    ["KP_Decimal"]=".", ["KP_Add"]="+", ["KP_Subtract"]="-",
    ["KP_Multiply"]="*", ["KP_Divide"]="/", ["KP_Equal"]="=",
    ["KP_Separator"]=",",
}

local function sync_live_preedit(ctx, env)
    if not is_active(ctx) then
        if last_preedit_sig ~= "||" then
            send_preedit("", {}, 0)
        end
        return
    end
    refresh_state()
    if cached_pass then
        if last_preedit_sig ~= "||" then
            send_preedit("", {}, 0)
        end
        return
    end
    if not ctx:is_composing() then
        send_preedit("", {}, 0)
        return
    end

    local ptext = ""
    local ok_p, pre = pcall(function() return ctx:get_preedit() end)
    if ok_p and pre and pre.text then
        ptext = pre.text
    else
        ptext = ctx.input or ""
    end

    local cands = {}
    local sel_in_page = 0
    local page_no = 0
    local has_next = false
    local page_size = env.ai_page_size or 6
    local seg = ctx.composition:back()
    if seg and ctx:has_menu() then
        local si = seg.selected_index or 0
        page_no = math.floor(si / page_size)
        local page_start = page_no * page_size
        sel_in_page = si - page_start
        for i = 0, page_size - 1 do
            local ok_c, c = pcall(function() return seg:get_candidate_at(page_start + i) end)
            if not ok_c or not c then break end
            cands[#cands + 1] = { t = c.text or "", c = c.comment or "" }
        end
        local ok_n, cn = pcall(function() return seg:get_candidate_at(page_start + page_size) end)
        has_next = (ok_n and cn ~= nil)
    end
    send_preedit(ptext, cands, sel_in_page, page_no, has_next)
end

function M.init(env)
    local dir = rime_api.get_user_data_dir()
    queue_path = dir .. "/lua/ai_buffer_queue.jsonl"
    state_path = dir .. "/lua/ai_buffer_state.txt"

    local page_size = env.engine.schema.page_size or 6
    env.ai_page_size = page_size

    local context = env.engine.context
    env.ai_option_conn = context.option_update_notifier:connect(function(ctx, name)
        if name == "ai_buffer" then
            local on = ctx:get_option("ai_buffer")
            last_preedit_sig = ""
            send_event('{"op":"toggle","enabled":' .. (on and "true" or "false") .. '}')
        elseif name == "ascii_mode" then
            if ctx:get_option("ascii_mode") then
                send_preedit("", {}, 0)
            end
        end
    end)

    -- 实时推送组句预编辑与候选词到统一渲染窗口
    env.ai_update_conn = context.update_notifier:connect(function(ctx)
        pcall(sync_live_preedit, ctx, env)
    end)
end

function M.fini(env)
    if env.ai_option_conn then
        env.ai_option_conn:disconnect()
        env.ai_option_conn = nil
    end
    if env.ai_update_conn then
        env.ai_update_conn:disconnect()
        env.ai_update_conn = nil
    end
end

function M.func(key, env)
    local context = env.engine.context
    -- 按键抬起时同步一次实时候选（确保 - / = / PageUp / PageDown / Up / Down 翻页和高亮及时刷新）
    if key:release() then
        if is_active(context) and context:is_composing() then
            pcall(sync_live_preedit, context, env)
        end
        return wanxiang.RIME_PROCESS_RESULTS.kNoop
    end

    if not context:get_option("ai_buffer") then
        return wanxiang.RIME_PROCESS_RESULTS.kNoop
    end

    refresh_state()
    -- 排除进程（终端、密码管理器、或正在缓冲框内部编辑）直接放行
    if cached_pass then
        return wanxiang.RIME_PROCESS_RESULTS.kNoop
    end

    local is_ascii = context:get_option("ascii_mode")
    -- 英文态下：缓冲区为空时完全直通；缓冲区已有内容时继续接管，避免输入内容脱离缓冲区
    if is_ascii and not cached_has_buf then
        return wanxiang.RIME_PROCESS_RESULTS.kNoop
    end

    local repr = key:repr()
    local is_ctrl = key:ctrl()
    local is_alt = key:alt()
    local is_shift = key:shift()

    -- ================= 正在组句 / 有候选菜单（仅中文态） =================
    if not is_ascii and context:is_composing() then
        -- 紧急逃生舱：Ctrl+Shift+Return 直接原生上屏，绕过缓存
        if is_ctrl and is_shift and (repr == "Control+Shift+Return" or repr == "Control+Shift+KP_Enter") then
            last_preedit_sig = "||"
            return wanxiang.RIME_PROCESS_RESULTS.kNoop
        end

        -- Ctrl+Return：提交候选文本进缓存并立刻触发 AI 查错
        if is_ctrl and not is_alt and not is_shift and (repr == "Control+Return" or repr == "Control+KP_Enter") then
            local text = context:get_commit_text()
            if text and text ~= "" and not should_skip_text(text, context.input) then
                send_append(text, true)
                context:clear()
                last_preedit_sig = "||"
                cached_has_buf = true
                return wanxiang.RIME_PROCESS_RESULTS.kAccepted
            end
            return wanxiang.RIME_PROCESS_RESULTS.kNoop
        end

        -- 普通 Return：将原始编码（例如英文词）收入缓存
        if not is_ctrl and not is_alt and not is_shift and (repr == "Return" or repr == "KP_Enter") then
            local raw = context.input
            if raw and raw ~= "" and not should_skip_text(raw, raw) then
                send_append(raw, false)
                context:clear()
                last_preedit_sig = "||"
                cached_has_buf = true
                return wanxiang.RIME_PROCESS_RESULTS.kAccepted
            end
            return wanxiang.RIME_PROCESS_RESULTS.kNoop
        end

        -- 空格选词上屏进缓冲
        if not is_ctrl and not is_alt and not is_shift and repr == "space" and context:has_menu() then
            local seg = context.composition:back()
            local cand = context:get_selected_candidate()
            if seg and cand and completes_input(context, cand, seg) then
                local prefix = confirmed_prefix(context)
                local full_text = prefix .. cand.text
                if not should_skip_text(full_text, context.input) then
                    send_append(full_text, false)
                    context:clear()
                    last_preedit_sig = "||"
                    cached_has_buf = true
                    return wanxiang.RIME_PROCESS_RESULTS.kAccepted
                end
            end
            return wanxiang.RIME_PROCESS_RESULTS.kNoop
        end

        -- 数字键选词（1~page_size）
        if not is_ctrl and not is_alt and not is_shift and context:has_menu() then
            local d = DIGIT_MAP[repr]
            local page_size = env.ai_page_size or 6
            if d and d <= page_size then
                local seg = context.composition:back()
                if seg then
                    local page_start = math.floor(seg.selected_index / page_size) * page_size
                    local cand = seg:get_candidate_at(page_start + d - 1)
                    if cand and completes_input(context, cand, seg) then
                        local prefix = confirmed_prefix(context)
                        local full_text = prefix .. cand.text
                        if not should_skip_text(full_text, context.input) then
                            send_append(full_text, false)
                            context:clear()
                            last_preedit_sig = "||"
                            cached_has_buf = true
                            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
                        end
                    end
                end
            end
        end

        -- 组句中的 BackSpace 仍交给 Rime 删除当前拼音字母
        return wanxiang.RIME_PROCESS_RESULTS.kNoop
    end

    -- ================= 非组句状态（中文输入态全量接管） =================

    -- 不抢焦点操作下半区 AI 查错/润色建议（Alt+Y 采纳 / Alt+N 跳过 / Alt+A 全采纳 / Alt+P 润色预览 / Alt+R 重新润色 / Alt+←→ 切换）
    if cached_has_buf and is_alt and not is_ctrl and not is_shift then
        if repr == "Alt+y" or repr == "Alt+Y" then
            send_event('{"op":"ai_accept"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif repr == "Alt+n" or repr == "Alt+N" then
            send_event('{"op":"ai_skip"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif repr == "Alt+a" or repr == "Alt+A" then
            send_event('{"op":"ai_accept_all"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif repr == "Alt+p" or repr == "Alt+P" then
            send_event('{"op":"ai_toggle_polish"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif repr == "Alt+r" or repr == "Alt+R" then
            send_event('{"op":"polish"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif repr == "Alt+g" or repr == "Alt+G" then
            send_event('{"op":"deep_check"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif repr == "Alt+Left" then
            send_event('{"op":"ai_prev"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif repr == "Alt+Right" then
            send_event('{"op":"ai_next"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end
    end

    -- Ctrl+Shift+E：把光标跳进缓冲文本框直接编辑
    if cached_has_buf and is_ctrl and is_shift and not is_alt and (repr == "Control+Shift+E" or repr == "Control+Shift+e") then
        send_event('{"op":"edit"}')
        return wanxiang.RIME_PROCESS_RESULTS.kAccepted
    end

    -- 接管退格（BackSpace / Ctrl+BackSpace）：仅在有缓冲内容时删除缓冲内容
    if cached_has_buf then
        -- 【非候选态 Esc】：清空缓冲区并隐藏窗口
        if not is_ctrl and not is_alt and not is_shift and repr == "Escape" then
            send_event('{"op":"clear"}')
            cached_has_buf = false
            cached_has_pend = false
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end

        -- 接管退格（BackSpace / Ctrl+BackSpace）：仅在有缓冲内容时删除缓冲内容
        if not is_ctrl and not is_alt and not is_shift and repr == "BackSpace" then
            send_event('{"op":"backspace"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end
        if is_ctrl and not is_alt and not is_shift and repr == "Control+BackSpace" then
            send_event('{"op":"backspace_word"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end

        -- 【Tab 切换建议位置】：有待处理建议时 Tab / Shift+Tab 切换高亮焦点
        if cached_has_pend and not is_ctrl and not is_alt then
            if not is_shift and repr == "Tab" then
                send_event('{"op":"buf_tab"}')
                return wanxiang.RIME_PROCESS_RESULTS.kAccepted
            elseif is_shift and (repr == "Shift+Tab" or repr == "ISO_Left_Tab" or repr == "Shift+ISO_Left_Tab") then
                send_event('{"op":"buf_shift_tab"}')
                return wanxiang.RIME_PROCESS_RESULTS.kAccepted
            end
        end

        -- 【非候选态空格】：有建议时采纳并跳下一条；全部建议完成后提交上屏；未查错时触发查错
        if not is_ctrl and not is_alt and not is_shift and repr == "space" then
            send_event('{"op":"buf_space"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end

        -- 【非候选态回车】：有建议时保留原文并跳下一条；无待处理建议或全部完成后提交上屏
        if not is_ctrl and not is_alt and not is_shift and (repr == "Return" or repr == "KP_Enter") then
            send_event('{"op":"buf_enter"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end

        -- 兼容快捷键：Ctrl+Return 查错 / Ctrl+Shift+Return 直出
        if is_ctrl and not is_alt and not is_shift and (repr == "Control+Return" or repr == "Control+KP_Enter") then
            send_event('{"op":"check"}')
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end
        if is_ctrl and is_shift and not is_alt and (repr == "Control+Shift+Return" or repr == "Control+Shift+KP_Enter") then
            send_event('{"op":"commit_raw"}')
            cached_has_buf = false
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end
    end

    -- 接管小键盘与字符输入（中文态下全量接管中文标点/数字/小键盘；英文态仅在缓冲区非空时接管 ASCII 字符/小键盘）
    if not is_ctrl and not is_alt then
        local base_key = repr:gsub("^Shift%+", "")

        -- 小键盘数字与运算符（无论中文态或有缓冲的英文态都收入缓冲区）
        local kp = KP_MAP[base_key]
        if kp then
            send_append(kp, false)
            cached_has_buf = true
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end

        if is_ascii then
            -- 缓冲区非空且处于英文态：拦截所有可打印半角 ASCII 字符（0x21..0x7E；Space 已在上方作为查错/采纳键处理）
            local kc = key.keycode
            if type(kc) == "number" and kc >= 0x21 and kc <= 0x7E then
                local ch = string.char(kc)
                if is_shift and kc >= 0x61 and kc <= 0x7A then
                    ch = string.upper(ch)
                end
                send_append(ch, false)
                cached_has_buf = true
                return wanxiang.RIME_PROCESS_RESULTS.kAccepted
            end
            return wanxiang.RIME_PROCESS_RESULTS.kNoop
        end

        if base_key == "quotedbl" then
            local ch = quote_double_open and "”" or "“"
            quote_double_open = not quote_double_open
            send_append(ch, false)
            cached_has_buf = true
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        elseif base_key == "apostrophe" then
            local ch = quote_single_open and "’" or "‘"
            quote_single_open = not quote_single_open
            send_append(ch, false)
            cached_has_buf = true
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end

        local pm = PUNCT_MAP[base_key]
        if pm then
            send_append(pm, false)
            cached_has_buf = true
            return wanxiang.RIME_PROCESS_RESULTS.kAccepted
        end

        if not is_shift then
            local dg = DIRECT_DIGITS[base_key]
            if dg then
                send_append(dg, false)
                cached_has_buf = true
                return wanxiang.RIME_PROCESS_RESULTS.kAccepted
            end
        end
    end

    return wanxiang.RIME_PROCESS_RESULTS.kNoop
end

return M
