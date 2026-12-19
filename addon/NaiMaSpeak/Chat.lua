local addonName, ns = ...

local CHAT_EVENTS = {
    "CHAT_MSG_SAY", "CHAT_MSG_YELL", "CHAT_MSG_WHISPER",
    "CHAT_MSG_PARTY", "CHAT_MSG_PARTY_LEADER",
    "CHAT_MSG_RAID", "CHAT_MSG_RAID_LEADER", "CHAT_MSG_RAID_WARNING",
    "CHAT_MSG_INSTANCE_CHAT", "CHAT_MSG_INSTANCE_CHAT_LEADER",
    "CHAT_MSG_GUILD", "CHAT_MSG_OFFICER", "CHAT_MSG_CHANNEL",
}

-- CJK Unified Ideographs (U+4E00..U+9FFF) start with UTF-8 lead bytes E4..E9.
local function HasChinese(text)
    return text:find("[\228-\233][\128-\191][\128-\191]") ~= nil
end

-- A named color code (|cnNAME:) as an ordinary one, looked up among the
-- game's color objects. A name the game does not know stays as it is, and its
-- text then takes the color around it.
local function NamedColor(name)
    local color = _G[name]
    if type(color) ~= "table" or type(color.r) ~= "number" or type(color.g) ~= "number"
        or type(color.b) ~= "number" then
        return nil
    end
    return "|cff" .. ns.Hex(color.r, color.g, color.b)
end

-- What this client calls the thing a link points to, by the kind of link and
-- the number in it. A link in chat shows the name in its sender's language; the
-- number is the same for everyone, so the game can give the name in ours. Nil
-- for a thing the game has not loaded yet: asking makes it load, and
-- `unnamed` then tells SendChat to try the line again shortly.
local unnamed = false
local HOLE = ns.HOLE
local OWN_NAME = {
    item = function(id)
        return C_Item and C_Item.GetItemNameByID and C_Item.GetItemNameByID(id) or GetItemInfo and (GetItemInfo(id))
    end,
    quest = function(id)
        local log = C_QuestLog or {}
        if log.RequestLoadQuestByID then log.RequestLoadQuestByID(id) end
        return log.GetTitleForQuestID and log.GetTitleForQuestID(id) or log.GetQuestInfo and (log.GetQuestInfo(id))
    end,
    spell = function(id)
        return C_Spell and C_Spell.GetSpellName and C_Spell.GetSpellName(id) or GetSpellInfo and (GetSpellInfo(id))
    end,
    achievement = function(id)
        return GetAchievementInfo and select(2, GetAchievementInfo(id))
    end,
}
OWN_NAME.enchant = OWN_NAME.spell

-- A link's text for the overlay: a Chinese name gives way to this client's
-- name for the thing, inside the brackets and after a quest's level
-- ("[[31] 名]"). The text stays as it is when the game has no name to give.
local function LinkText(kind, id, text)
    local lookup = OWN_NAME[kind]
    if not lookup or not HasChinese(text) then return text end
    local ok, name = pcall(lookup, tonumber(id))
    if not ok or not name or ns.IsSecret(name) or type(name) ~= "string" or name == "" then
        unnamed = true
        return text
    end
    return text:match("^[%[%]%d%s+]*") .. name .. text:match("[%]%s]*$")
end

-- The form of a word that goes with a number, of those the game is given as
-- "|4one:many;" ("|4one:few:many;" in Russian) after the number: "2 |4hour:hours;".
local function Counted(number, between, forms)
    local list = {}
    for form in forms:gmatch("[^:]+") do list[#list + 1] = form end
    local n = tonumber(number) or 0
    local form
    if #list < 3 then
        form = n == 1 and list[1] or list[2]
    elseif n % 10 == 1 and n % 100 ~= 11 then
        form = list[1]
    elseif n % 10 >= 2 and n % 10 <= 4 and (n % 100 < 12 or n % 100 > 14) then
        form = list[2]
    else
        form = list[3]
    end
    return number .. between .. (form or list[1] or "")
end

-- A line as the overlay draws it: links become their text, icons go, and the
-- color codes (|cAARRGGBB, |r, and |cnNAME: for unknown names) stay for the
-- companion to apply. Text the game draws but keeps from addons (a community
-- channel's messages, Battle.net names) is a token here: each is added to `held`
-- and leaves a hole for the text block to fill (see Block.lua), or, without
-- `held`, the line says that something is hidden.
local function Markup(text, held)
    text = text:gsub(HOLE, "")
    text = text:gsub("|cn([^:|]*):", NamedColor)
    text = text:gsub("|H(%a+):(%d+)[^|]*|h(.-)|h", LinkText)
    text = text:gsub("|H.-|h(.-)|h", "%1")
    text = text:gsub("|T.-|t", "")
    text = text:gsub("|A.-|a", "")
    text = text:gsub("|K.-|k", function(token)
        if not held then return "(hidden from addons)" end
        held[#held + 1] = token
        return HOLE
    end)
    text = text:gsub("(%d+)(%D-)|4([^;]*);", Counted)
    text = text:gsub("|n", " ")
    -- Tabs and newlines separate fields and lines on the strip. Not "%c",
    -- which in some locales also matches bytes inside Chinese characters.
    text = text:gsub("[%z\1-\31]", " ")
    return text
end

-- Length of the color code that starts at byte i, or nil if none does.
local function CodeLength(markup, i)
    if markup:find("^|c%x%x%x%x%x%x%x%x", i) then return 10 end
    if markup:find("^|r", i) then return 2 end
    local _, last = markup:find("^|cn[^:|]*:", i)
    return last and last - i + 1
end

-- Markup without its color codes: the text as read.
local function Plain(markup)
    local parts, i = {}, 1
    while i <= #markup do
        local code = CodeLength(markup, i)
        if code then
            i = i + code
        else
            local nextBar = markup:find("|", i + 1, true) or (#markup + 1)
            parts[#parts + 1] = markup:sub(i, nextBar - 1)
            i = nextBar
        end
    end
    return table.concat(parts)
end

-- Where in markup the text starts that follows `count` bytes of plain text.
-- Color codes at the cut stay with the part before it.
local function MarkupIndex(markup, count)
    local i, seen = 1, 0
    while i <= #markup do
        local code = CodeLength(markup, i)
        if code then
            i = i + code
        elseif seen >= count then
            break
        else
            i = i + 1
            seen = seen + 1
        end
    end
    return i
end

function ns.Hex(r, g, b)
    local function Byte(v)
        v = type(v) == "number" and v or 1
        return math.floor(math.max(0, math.min(1, v)) * 255 + 0.5)
    end
    return string.format("%02x%02x%02x", Byte(r), Byte(g), Byte(b))
end

-- One line for the overlay: "<kind>\t<prefix>\t<body>\t<rrggbb>\t<speaker>\t<number>".
-- Prefix and body are markup and together make the line as shown in chat, in
-- the given color; the speaker is the player's name as shown, or empty. Kind
-- 1 asks for the body to be translated; with 0 the line is shown as it is.
-- T, E and N are a line the player clicked a link on: to translate it again,
-- to explain it word by word, or to explain the speaker's name. They go ahead
-- of everything waiting, here and in the companion, and have no number. A
-- body too long for the strip is cut, so the fields after it always arrive.
-- Prefix and body may have holes, for what the game keeps from addons: the text
-- block gives the companion what goes in them, in order, under the line's
-- number. A speaker that is a hole is what goes in the first.
local function Line(kind, prefix, body, color, speaker, number)
    local fields = { kind, prefix, body, color, speaker or "", number }
    local others = #table.concat(fields, "\t") - #body
    fields[3] = ns.Truncate(body, math.max(ns.STRIP.maxText - others, 0))
    return table.concat(fields, "\t")
end

-- Sends a line the player asked for by a link or a command.
local function Ask(kind, prefix, body, color, speaker)
    local line = Line(kind, prefix, body, color, speaker)
    ns.SendToStrip(line, line)
end

-- The number tells the lines of the chat apart and puts them in order. The
-- strip shows the last of them again and again while nothing new waits, for a
-- companion that was not looking the first time (the game was covered, or the
-- companion not running); it drops the numbers it has seen. Numbers start at
-- the time of login, so they keep rising from one login to the next.
local number = time() * 1000

local function NextNumber()
    number = number + 1
    return string.format("%.0f", number)
end

local NAME_TRIES = 5 -- how many times a line is built again for the names of its links

-- Sends a line of the chat. `build` returns its kind (0 or 1), prefix, body,
-- color and speaker, or nothing for a line that is not sent, and last what goes
-- in the line's holes, which the text block shows. Where the game
-- could not yet name a link, the line goes out with the sender's Chinese name
-- for it, which the companion translates word for word. The game loads the
-- name meanwhile, so the line is built again the next few times the strip
-- repeats it; the companion puts a line that reads differently under the same
-- number in the earlier one's place.
local function SendChat(build)
    unnamed = false
    local kind, prefix, body, color, speaker, held = build()
    if not kind then return end
    local own = NextNumber()
    local line = Line(kind, prefix, body, color, speaker, own)
    local tries = unnamed and NAME_TRIES or 0
    -- An error here would stop the strip when it repeats the line.
    local function ShowHeld()
        if held and #held > 0 then pcall(ns.ShowInBlock, own, unpack(held)) end
    end
    -- The text block first: it is up only for a moment, and the companion has to be
    -- told where it is.
    ShowHeld()
    ns.SendToStrip(line)
    ns.RepeatOnStrip(function()
        if tries > 0 then
            unnamed = false
            local kind, prefix, body, color, speaker = build()
            if kind then line = Line(kind, prefix, body, color, speaker, own) end
            tries = unnamed and tries - 1 or 0
        end
        ShowHeld()
        return line
    end)
end

ns.Markup, ns.Plain, ns.MarkupIndex = Markup, Plain, MarkupIndex

-- A table that forgets its oldest keys beyond `keep`, and the function that sets one.
local function Ring(keep)
    local values, order, first, last = {}, {}, 1, 0
    return values, function(key, value)
        values[key] = value
        last = last + 1
        order[last] = key
        if last - first >= keep then
            values[order[first]] = nil
            order[first] = nil
            first = first + 1
        end
    end
end

-- The chat lines whose event has been seen, by the game's lineID: the message's
-- plain text if it has Chinese, false if not. By this the message is found in
-- the line a window words around it.
local handled, Remember = Ring(300)

-- The color the game gives a kind of line, as the player set it up.
local function LineColor(event, channelIndex)
    local kind = event:sub(10) -- after "CHAT_MSG_"
    local info = ChatTypeInfo and (kind == "CHANNEL" and ChatTypeInfo["CHANNEL" .. tostring(channelIndex)] or ChatTypeInfo[kind])
    return info or { r = 1, g = 1, b = 1 }
end

-- The names on the tabs of the game's chat windows, in window order.
function ns.ChatWindowNames()
    local names = {}
    if not FCF_GetChatWindowInfo then return names end
    for i = 1, NUM_CHAT_WINDOWS or 10 do
        local frame = _G["ChatFrame" .. i]
        local name = FCF_GetChatWindowInfo(i)
        if frame and type(name) == "string" and name ~= "" and (frame:IsShown() or frame.isDocked) then
            names[#names + 1] = name
        end
    end
    return names
end

-- The chat window with this name on its tab.
function ns.ChatWindowNamed(wanted)
    if not FCF_GetChatWindowInfo then return nil end
    for i = 1, NUM_CHAT_WINDOWS or 10 do
        local frame = _G["ChatFrame" .. i]
        if frame and FCF_GetChatWindowInfo(i) == wanted then return frame end
    end
end

-- The chat window chosen in the options for its lines to be copied to the overlay, if
-- one is and it still exists.
local function Chosen()
    local wanted = ns.db.sourceWindow
    if type(wanted) ~= "string" or wanted == "" then return nil end
    return ns.ChatWindowNamed(wanted)
end

-- Whether a chat window's lines go to the overlay: the chosen window's, or with none
-- chosen every window's but the combat log's.
local function Copied(frame)
    local chosen = Chosen()
    if chosen then return frame == chosen end
    return frame ~= COMBATLOG
end

local COMMUNITY = "CHAT_MSG_COMMUNITIES_CHANNEL"
local HIDDEN = "(hidden from addons)"

-- A value unless the game keeps it from addons.
local function Known(value)
    if not ns.IsSecret(value) then return value end
end

-- Whether the game gives a community channel's message another way than its chat
-- event, which gives a token: asked while the event is handled, for /tr /probe.
local communityContent = "no line seen yet"
local function AskCommunityContent()
    local ask = C_Club and C_Club.GetInfoFromLastCommunityChatLine
    local ok, info = pcall(ask)
    local content = ok and type(info) == "table" and info.content
    if not ask then
        communityContent = "cannot be asked for on this client"
    elseif ns.IsSecret(content) then
        communityContent = "kept from addons"
    elseif type(content) ~= "string" then
        communityContent = "not given"
    else
        communityContent = content:find("|K", 1, true) and "a token, as in the chat event" or "readable"
    end
end

function ns.CommunityContent()
    return "Community messages asked of C_Club: " .. communityContent
end

-- Remembers a chat event's message by its lineID, before a chat window words the line
-- and Mirror sends it: by that, Split finds where the message starts. A message that is
-- a token (a community channel's) is remembered with a hole for the text block to fill.
-- Returns the line's lineID and whether its message has Chinese, for its links. What
-- the game keeps back is left alone: the window's line comes kept back whole.
-- Arguments follow the CHAT_MSG_* payload: the 11th is the lineID.
local function Capture(event, msg, author, _, _, _, _, _, _, _, _, lineID)
    if event == COMMUNITY then AskCommunityContent() end
    if ns.IsSecret(msg) or ns.IsSecret(author) or ns.IsSecret(lineID) or type(msg) ~= "string" then return end
    if lineID ~= nil and handled[lineID] ~= nil then return lineID, handled[lineID] and HasChinese(handled[lineID]) or false end
    local chinese = HasChinese(msg)
    local hold = ns.BlockReady() and msg:find("|K", 1, true) ~= nil
    if lineID ~= nil then Remember(lineID, (chinese or hold) and Plain(Markup(msg, hold and {} or nil))) end
    return lineID, chinese
end

-- Breaks a line, as a chat window words it, into the part before the message
-- and the message, both as markup, and finds the speaker's name as shown.
-- Without Chinese in the message there is nothing to translate: then the
-- first part is nil and the second the whole line. With `hold`, what the game
-- keeps back leaves holes, and a message with one may be Chinese; what goes in
-- the holes is returned last.
local function Split(text, hold)
    -- The speaker's link holds the name as shown, and the lineID of the
    -- message Capture remembered. The overlay has no use for our own links.
    local lineID, shown = text:match("|Hplayer:[^:|]*:(%d+)[^|]*|h(.-)|h")
    -- A community channel's link has no lineID.
    shown = shown or text:match("|HplayerCommunity:[^|]*|h(.-)|h")
    local speaker = shown and Plain(Markup(shown)):gsub("^%[(.*)%]$", "%1") or ""
    if shown and shown:find("|K", 1, true) then speaker = "" end
    local message = lineID and handled[tonumber(lineID)]
    text = text:gsub(" *|Haddon:" .. addonName .. ":%a:%d+|h.-|h", "")

    local held = hold and {} or nil
    local markup = Markup(text, held)
    local plain = Plain(markup)
    local prefix, body = "", markup
    if HasChinese(plain) or plain:find(HOLE, 1, true) then
        -- The message starts where its remembered text is found, or failing
        -- that (icons, other addons' edits, a line long past) after the first ": ".
        local at = message and plain:find(message, 1, true)
        if not at then
            local _, last = plain:find(": ", 1, true)
            at = last and last + 1
        end
        if at and at > 1 then
            local cut = MarkupIndex(markup, at - 1)
            prefix, body = markup:sub(1, cut - 1), markup:sub(cut)
        end
    end
    -- Without Chinese in the body, only the speaker's name is Chinese, or nothing is.
    if HasChinese(Plain(body)) or body:find(HOLE, 1, true) then return prefix, body, speaker, held end
    return nil, markup, speaker, held
end

-- Sends a line as a chat window shows it.
local function SendShown(text, r, g, b)
    SendChat(function()
        local prefix, body, speaker, held = Split(text, ns.BlockReady())
        if prefix then return "1", prefix, body, ns.Hex(r, g, b), speaker, held end
        if ns.db.allLines then return "0", "", body, ns.Hex(r, g, b), speaker, held end
    end)
end

-- Every chat window that shows a line is handed it, one after the other in the same
-- instant, and the overlay shows it once. A text is counted by window: one that a window
-- gives no more often than another window already has is its copy of a line sent. Lines
-- that read the same at another moment, or twice in one window, are lines of their own;
-- and two messages of player chat never read the same, for the lineID in the speaker's link.
local instant, given
local function Repeated(frame, text)
    local now = GetTime()
    if now ~= instant then instant, given = now, {} end
    local times = given[text] or { most = 0 }
    given[text] = times
    times[frame] = (times[frame] or 0) + 1
    if times[frame] <= times.most then return true end
    times.most = times[frame]
    return false
end

-- A whisper may be shown twice at once, in a chat window and in a tab of its own, which
-- words it a little differently at times; and when the player moves a conversation to a
-- tab of its own, the game adds its past lines to that tab. The speaker's link in a
-- whisper's line holds the game's lineID for it, and by that a whisper is sent once.
local sent, Sent = Ring(500)
local function SentBefore(lineID)
    if sent[lineID] then return true end
    Sent(lineID, true)
    return false
end
local function WhisperAgain(text)
    local lineID = text:match("|HB?N?player:[^ ]-:(%d+):B?N?_?WHISPER[:|]")
    return lineID and SentBefore(tonumber(lineID))
end

-- The game's lineID for a line it keeps from addons, where that can be read: the game's
-- chat code hands a window a chat event's values after the line, and what a player
-- wrote comes with its lineID to read there. An announcement comes with none.
local function KeptLineID(eventArgs)
    local ok, lineID = pcall(function() return eventArgs[11] end)
    if ok and not ns.IsSecret(lineID) and type(lineID) == "number" then return lineID end
end

-- A line the game keeps from addons cannot be compared with another. One without a
-- lineID that follows such a line of the same instant, from a window that has given none
-- since that run of lines began, may be this window's copy of the one before: the
-- companion, which reads both, drops it if so.
local run = {} -- the windows of the run, when it was and the number of its last line
local function MayRepeat(frame)
    local now = GetTime()
    local goesOn = run.at == now and run.last == number and not run[frame]
    if not goesOn then run = { at = now } end
    run[frame], run.last = true, number + 1
    return goesOn
end

-- The lines the game kept from addons, by whether the text block could show them, and
-- how many more were left out as another window's copy, by their lineID. For /tr /probe.
local kept = { [true] = 0, [false] = 0 }
local copies = 0

-- Sends a line of a chat window that the game keeps from addons: the text block shows
-- all of it, as the window words it, for a line that is one hole. Which kind of line it
-- is and who said it cannot be told here; the companion parts it. A line with a lineID
-- is sent once, like a whisper. Kind 2 is a line without one that may repeat the one
-- before. Without the text block the line says that it is hidden, once for all the
-- windows that show it.
local function SendKept(frame, text, r, g, b, eventArgs)
    local lineID = KeptLineID(eventArgs)
    if lineID and SentBefore(lineID) then
        copies = copies + 1
        return
    end
    local again = not lineID and MayRepeat(frame)
    local color, own = ns.Hex(r, g, b), NextNumber()
    -- An error here would stop the strip when it repeats the line.
    local function InBlock() return ns.ShowInBlock(own, text) end
    local ok, shown = pcall(InBlock)
    local held = ok and shown == true
    if again and not held then return end
    kept[held] = kept[held] + 1
    local line = Line(held and (again and "2" or "1") or "0", "", held and HOLE or HIDDEN, color, "", own)
    ns.SendToStrip(line)
    ns.RepeatOnStrip(function()
        if held then pcall(InBlock) end
        return line
    end)
end

local function Mirror(frame, text, r, g, b, _, _, _, _, eventArgs)
    if not ns.db or not Copied(frame) then return end
    r, g, b = Known(r), Known(g), Known(b)
    if ns.IsSecret(text) then return SendKept(frame, text, r, g, b, eventArgs) end
    if type(text) ~= "string" then return end
    local again = WhisperAgain(text)
    if again == nil then again = Repeated(frame, text) end
    if again then return end
    SendShown(text, r, g, b)
    ns.NoteLinks(text)
end

-- The links after a line: [T] sends it to the overlay to be translated again
-- and [?] to be explained word by word, for a message with Chinese; [?N] has
-- the speaker's name explained, for a name with Chinese. A link names what it
-- asks for, as the kind of strip line to send, and the line.
local function Links(lineID, chineseMessage, chineseName)
    local function Link(kind, label)
        return "|Haddon:" .. addonName .. ":" .. kind .. ":" .. lineID .. "|h|cff66ccff" .. label .. "|r|h"
    end
    return (chineseMessage and (Link("T", "[T]") .. Link("E", "[?]")) or "") .. (chineseName and Link("N", "[?N]") or "")
end

-- Sends a line to the overlay when one of its links is clicked, read back from
-- the chat window it was clicked in, so any line still on show can be asked
-- for. The companion marks it as asked for and handles it first.
local function SendAgain(kind, lineID, clicked)
    local link = "|Haddon:" .. addonName .. ":%a:" .. lineID .. "|h"
    local windows = { clicked }
    for i = 1, NUM_CHAT_WINDOWS or 10 do windows[#windows + 1] = _G["ChatFrame" .. i] end
    for _, window in ipairs(windows) do
        local count = window.GetNumMessages and window:GetNumMessages()
        for i = 1, type(count) == "number" and count or 0 do
            local text, r, g, b = window:GetMessageInfo(i)
            if type(text) == "string" and not ns.IsSecret(text) and text:find(link) then
                local prefix, body, speaker = Split(text)
                if kind == "N" then
                    -- Only the name matters; the companion words the line itself.
                    Ask(kind, "", "", ns.Hex(r, g, b), speaker)
                elseif prefix then
                    Ask(kind, prefix, body, ns.Hex(r, g, b), speaker)
                end
                return
            end
        end
    end
    ns.Print("That line is no longer in a chat window, so it cannot be sent again.")
end

-- Asks the companion to explain a player's name, as a [?N] link does.
function ns.ExplainName(name)
    Ask("N", "", "", "ffffff", name)
end

-- A made-up Chinese line for the overlay, as if someone had said it.
function ns.SendTestLine(text)
    SendChat(function() return "1", "[Test]: ", text, "ffffff", "Test" end)
end

-- A made-up conversation, for trying the overlay or picturing it when chat is
-- quiet: event, channel name and number, speaker, class, message.
local DEMO = {
    { "CHAT_MSG_CHANNEL", "1. General - Undercity", 1, "奶茶 半糖", "PRIEST", "血色修道院 教堂 缺坦缺DD 有補 來的密我" },
    { "CHAT_MSG_CHANNEL", "2. Trade - City", 2, "老王 打鐵", "WARRIOR",
        "收 |cffffffff|Hitem:4338::::::::60:::::|h[魔紋布]|h|r 一組50銀 有多少收多少" },
    { "CHAT_MSG_WHISPER", nil, nil, "奶茶 半糖", "PRIEST", "你是術士嗎? 血色教堂缺DD 要不要來" },
    { "CHAT_MSG_PARTY_LEADER", nil, nil, "奶茶 半糖", "PRIEST", "人齊了 門口集合 大家先修裝" },
    { "CHAT_MSG_PARTY", nil, nil, "阿肥 不怕痛", "WARRIOR", "我坦 第一次來 路不熟 請多包涵" },
    { "CHAT_MSG_PARTY", nil, nil, "月光 小賊", "ROGUE", "沒關係 跟著我走 王的打法我會先講" },
    { "CHAT_MSG_PARTY", nil, nil, "熊貓 不吃竹", "MAGE", "開怪前等我變羊 不要打羊喔" },
    { "CHAT_MSG_GUILD", nil, nil, "Mira Oakheart", "DRUID", "anyone up for Uldaman later tonight?" },
    { "CHAT_MSG_SAY", nil, nil, "小魚 愛睡覺", "HUNTER", "有人要一起解血色十字軍的任務嗎" },
    { "CHAT_MSG_PARTY", nil, nil, "阿肥 不怕痛", "WARRIOR", "滅團了 抱歉 我一次拉太多" },
    { "CHAT_MSG_PARTY_LEADER", nil, nil, "奶茶 半糖", "PRIEST", "沒事 跑屍回來 這次慢慢拉" },
    { "CHAT_MSG_WHISPER", nil, nil, "月光 小賊", "ROGUE", "你打得不錯 下次再一起 加個好友吧" },
}
-- How the game words those kinds of line around the speaker's name; a channel's as the last.
local AROUND_NAME = {
    CHAT_MSG_SAY = { "[", "] says: " }, CHAT_MSG_WHISPER = { "[", "] whispers: " },
    CHAT_MSG_PARTY = { "[Party] [", "]: " }, CHAT_MSG_PARTY_LEADER = { "[Party Leader] [", "]: " },
    CHAT_MSG_GUILD = { "[Guild] [", "]: " }, CHAT_MSG_CHANNEL = { "[", "]: " },
}
local DEMO_GAP = 1.5 -- seconds between its lines
local demoID = 2 ^ 30 -- its lineIDs, clear of the game's

-- The time a chat window starts a line with, if the player has that on.
local function Stamp()
    local stamp = GetChatTimestampFormat and GetChatTimestampFormat() or CHAT_TIMESTAMP_FORMAT
    return type(stamp) == "string" and date(stamp) or ""
end

-- Plays the conversation: each line is added to the chosen chat window, or the
-- main one, worded and colored as the game would, and reaches the overlay the
-- way real chat does. Nothing is said in chat; only this player sees it.
function ns.Demo()
    for i, line in ipairs(DEMO) do
        C_Timer.After((i - 1) * DEMO_GAP, function()
            local event, channel, index, name, class, msg = unpack(line, 1, 6)
            demoID = demoID + 1
            local chinese = HasChinese(msg)
            Remember(demoID, chinese and Plain(Markup(msg)))
            local info = LineColor(event, index)
            local r, g, b = info.r, info.g, info.b
            local color = RAID_CLASS_COLORS and RAID_CLASS_COLORS[class]
            local shown = color and color.colorStr and ("|c" .. color.colorStr .. name .. "|r") or name
            local around = AROUND_NAME[event]
            local text = Stamp() .. (channel and ("[" .. channel .. "] ") or "")
                .. around[1] .. "|Hplayer:" .. name .. ":" .. demoID .. ":" .. event:sub(10) .. "|h" .. shown .. "|h"
                .. around[2] .. msg
            if ns.db.showLinks and (chinese or HasChinese(name)) then
                text = text .. " " .. Links(demoID, chinese, HasChinese(name))
            end
            -- The window's hook sends the line.
            (Chosen() or DEFAULT_CHAT_FRAME):AddMessage(text, r, g, b)
        end)
    end
end

-- Made-up lines as a chat window words them, each with its color, for trying the way
-- chat takes while the game keeps it from addons, away from a battleground: a whisper
-- got and one sent, an emote, a line with two of the game's icons (one as high as the
-- text, and one higher, with a row of text above it and one below), a line of the
-- greatest length chat allows, and one that two chat windows show. The whisper is shown
-- by two windows as well, and comes with a lineID, as what a player writes does.
local KEPT_DEMO = {
    { "[月光 小賊] whispers: 你在哪 快來旗子這裡", 1, 0.5, 1, true, true },
    { "To [月光 小賊]: 馬上到 等我一下", 1, 0.5, 1 },
    { "You wave at 月光 小賊.", 1, 0.5, 0.25 },
    { "[Instance] [奶茶 半糖-暗影之月]: |TInterface\\TargetingFrame\\UI-RaidTargetingIcon_8:0|t 集合打旗 "
        .. "|TInterface\\ChatFrame\\UI-ChatIcon-ArmoryChat:14:14:0:0:16:16:0:16:0:16|t 別在路上打架 大家跟好隊長 不要單獨行動", 1, 0.5, 0 },
    { "[Instance Leader] [奶茶 半糖-暗影之月]: " .. ("stay with the flag carrier and call incoming. "):rep(6):sub(1, 248) .. ", done.", 1, 0.28, 0.04 },
    { "[Guild] [阿肥 不怕痛]: 打完來公會副本嗎", 0.25, 1, 0.25, true },
}

-- Plays those lines the way a line the game keeps from addons goes: whole, through the
-- text block. They are in no chat window; only the overlay shows them.
function ns.DemoKept()
    local window, other = {}, {}
    for i, line in ipairs(KEPT_DEMO) do
        C_Timer.After((i - 1) * DEMO_GAP, function()
            local text, r, g, b, twice, numbered = unpack(line, 1, 6)
            text = Stamp() .. text
            local eventArgs
            if numbered then
                demoID = demoID + 1
                eventArgs = { [11] = demoID }
            end
            SendKept(window, text, r, g, b, eventArgs)
            if twice then SendKept(other, text, r, g, b, eventArgs) end
        end)
    end
end

-- Runs Mirror for tests, and behind the hook where an error must not reach the chat window.
function ns.MirrorLine(...)
    local ok, problem = pcall(Mirror, ...)
    if not ok then ns.mirrorSource = "failed: " .. tostring(problem) end
end

-- How the lines the game kept from addons have fared, for /tr /probe.
function ns.KeptLines()
    return "Lines hidden from addons: " .. kept[true] .. " shown by the text block and " .. kept[false] .. " not; "
        .. copies .. " more left out as copies, by the game's number for them"
end

-- Runs before a chat window words and adds the line, so Mirror finds it
-- remembered. Adds the links to a line with Chinese in its message or in its
-- speaker's name.
local function Filter(_, event, msg, author, ...)
    local lineID, chinese = Capture(event, msg, author, ...)
    local named = type(author) == "string" and not ns.IsSecret(author) and HasChinese(author)
    if not lineID or not ns.db.showLinks or not (chinese or named) then return false end
    return false, msg .. " " .. Links(lineID, chinese, named), author, ...
end

-- A community channel's line: the game keeps its message from addons, so only
-- the speaker's name can be asked about. The 11th argument is the lineID.
local function CommunityFilter(_, event, msg, author, ...)
    Capture(event, msg, author, ...)
    local lineID = select(9, ...)
    if ns.IsSecret(msg) or ns.IsSecret(author) or ns.IsSecret(lineID) then return false end
    if not ns.db.showLinks or type(msg) ~= "string" or type(lineID) ~= "number" then return false end
    if type(author) ~= "string" or not HasChinese(author) then return false end
    return false, msg .. " " .. Links(lineID, false, true), author, ...
end

-- Hooks every chat window once, those of whispers too, which the game makes as they are
-- needed, numbered on from the others; Mirror acts on the ones copied.
local hooked = {}
local function HookWindows()
    local count = 0
    while _G["ChatFrame" .. count + 1] do
        count = count + 1
        local frame = _G["ChatFrame" .. count]
        if not hooked[frame] and type(frame.AddMessage) == "function" and hooksecurefunc then
            hooksecurefunc(frame, "AddMessage", ns.MirrorLine)
            hooked[frame] = true
        end
    end
    ns.mirrorSource = count .. " chat windows hooked"
end

function ns.InitChat()
    -- Mainline moved some ChatFrame_ globals into ChatFrameUtil; probe both.
    local addFilter = ChatFrame_AddMessageEventFilter
    ns.filterSource = "ChatFrame_AddMessageEventFilter"
    if not addFilter and ChatFrameUtil and ChatFrameUtil.AddMessageEventFilter then
        addFilter = ChatFrameUtil.AddMessageEventFilter
        ns.filterSource = "ChatFrameUtil.AddMessageEventFilter"
    end
    if not addFilter then
        ns.filterSource = "none"
        ns.Print("No chat filter API found. A copied chat window may translate the speaker's name with the line.")
    else
        for _, event in ipairs(CHAT_EVENTS) do addFilter(event, Filter) end
        addFilter("CHAT_MSG_COMMUNITIES_CHANNEL", CommunityFilter)
    end

    HookWindows()
    if hooksecurefunc and FCF_OpenTemporaryWindow then hooksecurefunc("FCF_OpenTemporaryWindow", HookWindows) end

    -- Clicks on |Haddon:...| links arrive through EventRegistry.
    if EventRegistry and EventRegistry.RegisterCallback then
        EventRegistry:RegisterCallback("SetItemRef", function(_, link, _, _, window)
            local name, kind, lineID = tostring(link):match("^addon:([^:]+):([TEN]):(%d+)")
            if name == addonName then SendAgain(kind, lineID, type(window) == "table" and window or nil) end
        end, ns)
        ns.linkSource = "EventRegistry SetItemRef"
    else
        ns.linkSource = "none: the links after chat lines do nothing on this client"
    end
end
