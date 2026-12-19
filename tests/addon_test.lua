-- Tests for the addon, run outside the game with Lua 5.1:
--     lua5.1 tests/addon_test.lua        (from the repository root)
-- The game's functions the addon calls are replaced by small stand-ins, and what the
-- addon would draw on the pixel strip is collected as text.

local ADDON = "addon/NaiMaSpeak/"

-- An object whose every method does nothing and returns another such object, standing
-- in for frames, textures and buttons.
local function Dummy()
    return setmetatable({}, { __index = function() return function() return Dummy() end end })
end

-- A chat window: AddMessage and HookScript are real enough to hook, the rest is a dummy.
local function ChatWindow()
    local window = Dummy()
    window.added, window.scripts, window.isDocked = {}, {}, true
    window.AddMessage = function(self, text, r, g, b) self.added[#self.added + 1] = { text, r, g, b } end
    window.GetNumMessages = function(self) return #self.added end
    window.GetMessageInfo = function(self, i) return unpack(self.added[i]) end
    window.Clear = function(self) self.added = {} end
    window.messageTypeList, window.channelList = {}, {}
    window.HookScript = function(self, script, fn) self.scripts[script] = fn end
    return window
end

local printed, said, opened, timers = {}, {}, {}, {}
strlower, strtrim = string.lower, function(s) return (s:gsub("^%s+", ""):gsub("%s+$", "")) end
-- The text block's frame and its text: the game has the font only once `fontLoaded` is
-- set, and what the block is given to show is collected.
local fontLoaded, blockShown = false, {}
local blockText = Dummy()
blockText.SetFont = function() return fontLoaded end
-- The game loads a font only once a text on a shown frame has asked for it.
local fontAsked
local fontFrame = Dummy()
fontFrame.CreateFontString = function()
    local text = Dummy()
    text.SetFont = function(_, file) fontAsked = file end
    return text
end
blockText.SetText = function(_, text) blockShown[#blockShown + 1] = text end
local blockFrame = Dummy()
blockFrame.CreateFontString = function() return blockText end
-- The links panel's list: what it is given to show is collected, and its scripts kept.
local panel = Dummy()
panel.lines, panel.scripts = {}, {}
panel.AddMessage = function(self, text) self.lines[#self.lines + 1] = text end
panel.Clear = function(self) self.lines = {} end
panel.SetScript = function(self, name, fn) self.scripts[name] = fn end
panel.GetScrollOffset = function() return 0 end
-- The links panel itself, which says where it is and is told where to be, and the
-- corner it is resized by, a button of the list's.
local linksFrame = Dummy()
linksFrame.GetLeft, linksFrame.GetTop = function() return 300 end, function() return 400 end
linksFrame.GetWidth, linksFrame.GetHeight = function() return 250 end, function() return 120 end
linksFrame.SetPoint = function(self, ...) self.at = { ... } end
linksFrame.SetSize = function(self, ...) self.size = { ... } end
local corner = Dummy()
corner.scripts = {}
corner.SetScript = function(self, name, fn) self.scripts[name] = fn end
corner.SetShown = function(self, shown) self.shown = shown end
function CreateFrame(kind, name, parent, template)
    -- The game's own frame for text with links is not stood in for: the addon then
    -- takes the clicks itself.
    if template == "InlineHyperlinkFrameTemplate" then error("no such template") end
    return name == "NaiMaSpeakBlock" and blockFrame or name == "NaiMaSpeakFont" and fontFrame or name == "NaiMaSpeakLinks" and linksFrame
        or kind == "ScrollingMessageFrame" and panel or parent == panel and corner or Dummy()
end
local followed = {}
function SetItemRef(link, _, button) followed[#followed + 1] = link .. " " .. button end
UIParent = Dummy()
DEFAULT_CHAT_FRAME = { AddMessage = function(_, text) printed[#printed + 1] = text end }
SlashCmdList = {}
StaticPopupDialogs = {}
local popup
function StaticPopup_Show(which, _, _, data) popup = { dialog = StaticPopupDialogs[which], data = data } end
C_Timer = { After = function(_, fn) timers[#timers + 1] = fn end, NewTicker = function() return Dummy() end }
function time() return 1700000000 end
local clock = 0 -- seconds since the game started
function GetTime() return clock end
function GetPhysicalScreenSize() return 1920, 1080 end
local fullscreen = false
function GetCVarBool(name) return name ~= "gxMaximize" or fullscreen end
function GetAddOnMetadata() return "0.0.1" end
function hooksecurefunc(object, name, hook)
    if type(object) == "string" then object, name, hook = _G, object, name end
    local original = object[name]
    object[name] = function(...) original(...); hook(...) end
end
function SendChatMessage(text, kind) said[#said + 1] = kind .. " " .. text end
function ChatFrame_OpenChat(text) opened[#opened + 1] = text end
local filters = {}
function ChatFrame_AddMessageEventFilter(event, fn) filters[event] = fn end
NUM_CHAT_WINDOWS = 2
ChatFrame1, ChatFrame2 = ChatWindow(), ChatWindow()
-- A whisper's own tab, which the game makes when the first whisper comes.
function FCF_OpenTemporaryWindow() ChatFrame3 = ChatWindow() end
local tabNames = { "General", "Pick" }
function FCF_GetChatWindowInfo(i) return tabNames[i], 14 end
ChatTypeInfo = {
    SAY = { r = 1, g = 1, b = 1 }, GUILD = { r = 0.25, g = 1, b = 0.25, colorNameByClass = true },
    SYSTEM = { r = 1, g = 1, b = 0 }, CHANNEL = { r = 1, g = 0.75, b = 0.75 }, CHANNEL2 = { r = 0, g = 0.5, b = 1 },
}
RAID_CLASS_COLORS = { MAGE = { colorStr = "ff3fc7eb" } }
local itemNames = { [4338] = "Mageweave Cloth" }
function GetItemInfo(id) return itemNames[id] end
C_QuestLog = { GetTitleForQuestID = function(id) return id == 681 and "Stromgarde Badges" or nil end }
RED_FONT_COLOR = { r = 1, g = 0.125, b = 0.125 }
local clickLink
EventRegistry = {
    RegisterCallback = function(_, _, fn) clickLink = function(link, window) fn(nil, link, "[T]", "LeftButton", window) end end,
}

-- Load the addon as the game does, in the order of NaiMaSpeak.toc, and log in.
local ns = {}
for _, file in ipairs({ "Core.lua", "Strip.lua", "Block.lua", "Chat.lua", "Layout.lua", "Tabs.lua", "Buttons.lua", "Links.lua", "Minimap.lua", "Options.lua" }) do
    assert(loadfile(ADDON .. file))("NaiMaSpeak", ns)
end
ns.handlers.ADDON_LOADED("NaiMaSpeak")
ns.handlers.PLAYER_LOGIN()

-- The strip shows one frame at a time; `Frames` plays out the waiting ones and returns
-- the text of each frame shown since the last call, tabs written as " | ". The numbers
-- that end chat lines are left out, and no line is shown again, except where that is
-- what is tested.
ns.db.repeatLines = 0
local frames, numbered = {}, false
local encode = ns.EncodeFrame
ns.EncodeFrame = function(seq, text)
    if not numbered then text = (text .. "\n"):gsub("\t17%d+\n", "\n"):sub(1, -2) end
    frames[#frames + 1] = text:gsub("\t", " | ")
    return encode(seq, text)
end
local function Frames()
    while #timers > 0 do table.remove(timers, 1)() end
    local shown = frames
    frames = {}
    return shown
end
Frames() -- what was sent at login

local failures = 0
local function Check(name, got, want)
    if type(got) == "table" then got = table.concat(got, "\n") end
    if type(want) == "table" then want = table.concat(want, "\n") end
    if got ~= want then
        failures = failures + 1
        print("FAILED: " .. name .. "\n  got:  " .. tostring(got):gsub("\n", "\n        ") .. "\n  want: " .. tostring(want):gsub("\n", "\n        "))
    end
end

-- A line of player chat as the game delivers it: its event through a chat window's
-- filter, then the window words the line around the message as the filter left it and
-- adds it. Returns the lineID and that message.
local WORDING = { CHAT_MSG_SAY = "%s says: ", CHAT_MSG_GUILD = "[Guild] %s: ", CHAT_MSG_CHANNEL = "%s: " }
local lineID = 0
local function Chat(event, text, channel, channelIndex)
    lineID = lineID + 1
    local args = { text, "Bob", "", channel or "", "", "", 0, channelIndex or 0, "", 0, lineID, "guid-1" }
    filters[event](nil, event, unpack(args))
    local _, shown = filters[event](nil, event, unpack(args))
    local kind = event:sub(10)
    local info = ChatTypeInfo[channelIndex and kind .. channelIndex or kind]
    local name = "|Hplayer:Bob:" .. lineID .. ":" .. kind .. "|h[" .. (info.colorNameByClass and "|cff3fc7ebBob|r" or "Bob") .. "]|h"
    ChatFrame1:AddMessage((channel and ("[" .. channel .. "] ") or "") .. WORDING[event]:format(name) .. (shown or text), info.r, info.g, info.b)
    return lineID, shown or text
end

function GetUnitName(unit, whole) return unit == "player" and whole and "Nors Darkraven" or nil end
ns.SayVersion()
Check("the version is told, with the one the game read at its start and the character", Frames(),
    { "V | " .. ns.VERSION .. " | 0.0.1 | Nors Darkraven" })

-- Every chat window, with none chosen -----------------------------------------------------

Chat("CHAT_MSG_SAY", "hello |cffff0000red|r")
Chat("CHAT_MSG_GUILD", "副本缺補")
Chat("CHAT_MSG_CHANNEL", "wts |cffa335ee|Hitem:1|h[Sword]|h|r |TInterface\\icon:0|t", "2. Trade - City", 2)
ChatFrame1:AddMessage("Bob has come online.", 1, 1, 0)
Check("each line a chat window shows is sent, worded and colored as the window does", Frames(), {
    "0 |  | [Bob] says: hello |cffff0000red|r | ffffff | Bob",
    "1 | [Guild] [|cff3fc7ebBob|r]:  | 副本缺補 | 40ff40 | Bob\n"
        .. "0 |  | [2. Trade - City] [Bob]: wts |cffa335ee[Sword]|r  | 0080ff | Bob\n"
        .. "0 |  | Bob has come online. | ffff00 | ",
})

-- A line reaches every window that shows it, one after the other; two lines that read
-- the same reach each window twice.
FCF_OpenTemporaryWindow()
for _ = 1, 2 do
    ChatFrame1:AddMessage("You receive loot: [Linen Cloth].", 1, 1, 0)
    ChatFrame3:AddMessage("You receive loot: [Linen Cloth].", 1, 1, 0)
end
ChatFrame3:AddMessage("To [Bob]: on my way", 1, 0.5, 1)
COMBATLOG = ChatFrame2
ChatFrame2:AddMessage("Bob hits you for 5.", 1, 1, 1)
COMBATLOG = nil
Check("a line that several windows show is sent once, a whisper tab made later is copied too, and the combat log is not", Frames(), {
    "0 |  | You receive loot: [Linen Cloth]. | ffff00 | ",
    "0 |  | You receive loot: [Linen Cloth]. | ffff00 | \n0 |  | To [Bob]: on my way | ff80ff | ",
})
clock = clock + 1
ChatFrame3:AddMessage("You receive loot: [Linen Cloth].", 1, 1, 0)
Check("the same text a moment later is another line", Frames(), { "0 |  | You receive loot: [Linen Cloth]. | ffff00 | " })

-- A whisper shown both in a chat window and in a tab of its own, which words it with an
-- icon after the name; later the game adds the conversation's lines to a tab again.
local function Whisper(window, id, text, icon)
    window:AddMessage("|Hplayer:Bob-Realm:" .. id .. ":WHISPER:BOB-REALM|h[Bob]|h" .. (icon or "") .. " whispers: " .. text, 1, 0.5, 1)
end
Whisper(ChatFrame1, 7001, "hi")
Whisper(ChatFrame3, 7001, "hi", " |A:friendslist-recentallies-yellow:11:11|a")
ChatFrame1:AddMessage("To |HBNplayer:|Kq5|k:31:7002:BN_WHISPER:|Kq5|k|h[|Kq5|k]|h: on my way", 0, 1, 0.96)
ChatFrame3:AddMessage("To |HBNplayer:|Kq5|k:31:7002:BN_WHISPER:|Kq5|k|h[|Kq5|k]|h: on my way", 0, 1, 0.96)
clock = clock + 60
Whisper(ChatFrame3, 7001, "hi")
Whisper(ChatFrame3, 7003, "hi")
Whisper(ChatFrame3, 7004, "hi")
Check("a whisper is sent once however many windows show it and whenever, and another that reads the same is another line", Frames(), {
    "0 |  | [Bob] whispers: hi | ff80ff | Bob",
    "0 |  | To [(hidden from addons)]: on my way | 00fff5 | \n0 |  | [Bob] whispers: hi | ff80ff | Bob\n0 |  | [Bob] whispers: hi | ff80ff | Bob",
})

NaiMaSpeakDB.allLines = false
Chat("CHAT_MSG_SAY", "plain")
Chat("CHAT_MSG_SAY", "缺坦")
Check("without allLines only Chinese lines are sent", Frames(), { "1 | [Bob] says:  | 缺坦 | ffffff | Bob" })
NaiMaSpeakDB.allLines = true

-- [T] links-- A copied chat window ----------------------------------------------------------------

-- [T] links ------------------------------------------------------------------------------

local asked, withLink = Chat("CHAT_MSG_GUILD", "缺補")
local _, plainLine = Chat("CHAT_MSG_SAY", "no link here")
Check("a Chinese line gets its two links", withLink,
    "缺補 |Haddon:NaiMaSpeak:T:" .. asked .. "|h|cff66ccff[T]|r|h|Haddon:NaiMaSpeak:E:" .. asked .. "|h|cff66ccff[?]|r|h")
Check("other lines get none", plainLine, "no link here")
Frames()
-- The line as a chat window shows it, long after the addon forgot the message itself.
ChatFrame1:Clear()
ChatFrame1:AddMessage("|Hplayer:Bob:424242:GUILD|h[|cff3fc7ebBob|r]|h: " .. withLink, 0.25, 1, 0.25)
ChatFrame1:AddMessage("|Hplayer:小明:424243:SAY|h[|cff3fc7eb小明|r]|h says: hi |Haddon:NaiMaSpeak:N:77|h[?N]|h", 1, 1, 1)
Frames()
ns.SendToStrip("0\t\twaiting 1")
ns.SendToStrip("0\t\twaiting 2")
clickLink("addon:NaiMaSpeak:T:" .. asked, ChatFrame1)
clickLink("addon:NaiMaSpeak:E:" .. asked, ChatFrame1)
clickLink("addon:Other:T:" .. asked, ChatFrame1)
clickLink("item:1", ChatFrame1)
clickLink("addon:NaiMaSpeak:N:77")
Check("a click sends the line, read from the window, ahead of what is waiting", Frames(), {
    "0 |  | waiting 1",
    "N |  |  | ffffff | 小明\nE | [|cff3fc7ebBob|r]:  | 缺補 | 40ff40 | Bob\nT | [|cff3fc7ebBob|r]:  | 缺補 | 40ff40 | Bob\n0 |  | waiting 2",
})
local _, named = filters.CHAT_MSG_SAY(nil, "CHAT_MSG_SAY", "hello", "小明", "", "", "", "", 0, 0, "", 0, 555555, "guid-2")
Check("an English line from a Chinese name gets only the name's link", named, "hello |Haddon:NaiMaSpeak:N:555555|h|cff66ccff[?N]|r|h")
local _, hidden = filters.CHAT_MSG_COMMUNITIES_CHANNEL(nil, "CHAT_MSG_COMMUNITIES_CHANNEL", "|Kx37|k", "小明", "", "", "", "", 0, 8, "", 0, 555556, "guid-2")
Check("a community channel's line, its message hidden, gets the name's link too", hidden, "|Kx37|k |Haddon:NaiMaSpeak:N:555556|h|cff66ccff[?N]|r|h")
Frames()
ChatFrame1:AddMessage("|HplayerCommunity:小明:57:1:17:15|h[小明]|h: " .. hidden, 1, 1, 1)
Frames()
clickLink("addon:NaiMaSpeak:N:555556", ChatFrame1)
Check("and a click on it asks about the name", Frames(), { "N |  |  | ffffff | 小明" })
Frames()
printed = {}
clickLink("addon:NaiMaSpeak:T:99999", ChatFrame1)
Check("a line no window shows any more says so", #printed, 1)
NaiMaSpeakDB.showLinks = false
local _, unlinked = Chat("CHAT_MSG_GUILD", "缺坦")
Check("no links with the option off", unlinked, "缺坦")
NaiMaSpeakDB.showLinks = true
Frames()

-- One chat window chosen ---------------------------------------------------------------

NaiMaSpeakDB.sourceWindow = "Pick"
local id, linked = Chat("CHAT_MSG_GUILD", "來打副本 |cffa335ee|Hitem:1|h[劍]|h|r")
Check("another window's lines are not sent while one is chosen", Frames(), {})

local function Shown(text, r, g, b) ChatFrame2:AddMessage(text, r or 1, g or 1, b or 1) end
Shown("|Hchannel:GUILD|h[Guild]|h |Hplayer:Bob:" .. id .. ":GUILD|h[|cff3fc7ebBob|r]|h: " .. linked, 0.25, 1, 0.25)
ChatFrame1:AddMessage("not the copied window", 1, 1, 1)
Shown("|cff33ff99DBM|r: Pull in |cffffff005|r")
Shown("12:30 |Hplayer:小明:999:SAY|h[小明]|h says: hello there")
Shown("12:31 |Hchannel:channel:8|h[8. Global]|h |HplayerCommunity:小明:57:1:1795077845730000:156503|h[|cffc69b6d小明|r]|h: |Kx37|k")
Shown("|Hplayer:小明:998:SAY|h[小明]|h says: {star} 缺坦")
Shown("你獲得了物品", 1, 1, 0)
Shown("|cnRED_FONT_COLOR:Low health|r and |cnNO_SUCH_COLOR:this|r")
Check("the chosen window's lines, split where the message starts", Frames(), {
    "1 | [Guild] [|cff3fc7ebBob|r]:  | 來打副本 |cffa335ee[劍]|r | 40ff40 | Bob",
    "0 |  | |cff33ff99DBM|r: Pull in |cffffff005|r | ffffff | \n"
        .. "0 |  | 12:30 [小明] says: hello there | ffffff | 小明\n"
        .. "0 |  | 12:31 [8. Global] [|cffc69b6d小明|r]: (hidden from addons) | ffffff | 小明\n"
        .. "1 | [小明] says:  | {star} 缺坦 | ffffff | 小明\n"
        .. "1 |  | 你獲得了物品 | ffff00 | \n"
        .. "0 |  | |cffff2020Low health|r and |cnNO_SUCH_COLOR:this|r | ffffff | ",
})

Shown(string.rep("長", 200))
local long = Frames()[1]
Check("a line too long for a frame keeps its color at the end", long:sub(-12), " | ffffff | ")
Check("and fits the frame", #long <= ns.STRIP.maxText + 8, true) -- " | " is 2 longer than a tab, 4 times
NaiMaSpeakDB.sourceWindow = ""

-- Chat the game keeps from addons ----------------------------------------------------------

-- During a boss fight or in a battleground a chat window is handed its lines as values
-- to show, not to read, and so are a chat event's text and speaker.
local SECRET = {}
function issecretvalue(value) return value == SECRET end
-- The lines shown, each without its number.
local function Numbered()
    local lines = {}
    for line in table.concat(Frames(), "\n"):gmatch("[^\n]+") do lines[#lines + 1] = line:gsub(" | 17%d+$", "") end
    return lines
end

numbered = true
Check("a hidden event is left alone", filters.CHAT_MSG_SAY(nil, "CHAT_MSG_SAY", SECRET, SECRET, "", "", SECRET, "", 0, 0, "", 0, 9001, SECRET), false)
ChatFrame1:AddMessage(SECRET, 0.25, 1, 0.25)
ChatFrame3:AddMessage(SECRET, 0.25, 1, 0.25)
ChatFrame1:AddMessage(SECRET, SECRET, SECRET, SECRET)
Check("without the text block a hidden line says so, once for the windows that show it, in its color if that is told", Numbered(), {
    "0 |  | (hidden from addons) | 40ff40 | ",
    "0 |  | (hidden from addons) | ffffff | ",
})
NaiMaSpeakDB.sourceWindow, clock = "Pick", clock + 1
ChatFrame2:AddMessage(SECRET, 1, 1, 0, 1, nil, nil, "CHAT_MSG_SAY", { SECRET, SECRET, [11] = SECRET })
ChatFrame1:AddMessage(SECRET, 1, 1, 1)
Check("of a chosen window's hidden lines too, and no other's", Numbered(), { "0 |  | (hidden from addons) | ffff00 | " })
Check("the probe counts them", ns.KeptLines(), "Lines hidden from addons: 0 shown by the text block and 3 not; 0 more left out as copies, by the game's number for them")
NaiMaSpeakDB.sourceWindow = ""
numbered, frames = false, {}

-- The text block ---------------------------------------------------------------------------

-- What the game keeps from addons leaves holes in a line, and the text block shows what
-- goes in them under the line's number, once the game has loaded the code font: a start
-- character ("// " below), the number in three characters, each stretch after a hole
-- character (" / "), and an end character (" //").
local HOLE = ns.HOLE
-- The number those three characters stand for: each is 15 bits of it, from U+4E00 on.
local function Long(short)
    local number = 0
    for a, b, c in short:gmatch("(.)(.)(.)") do
        number = number * 32768 + (a:byte() - 224) * 4096 + (b:byte() - 128) * 64 + c:byte() - 128 - 0x4E00
    end
    return string.format("%.0f", number)
end
local function InBlock(numbered)
    local shown = blockShown
    blockShown = {}
    local text = table.concat(shown, "\n"):gsub("\239\191\185(.........)", function(short) return "// " .. (numbered and Long(short) or "<number>") end)
    return (text:gsub(HOLE, " / "):gsub("\239\191\187", " //"))
end
Check("without the font the text block is not used", ns.BlockState(),
    "Text block: not in use: the game has not loaded the font; shown 0 times")
Check("the font is asked for on a frame that is shown, without which the game does not load it", fontAsked,
    "Interface\\AddOns\\NaiMaSpeak\\Code.ttf")
fontLoaded = true
ns.InitBlock()
-- A community channel's message is a token only the game can turn into text: the
-- window's line has the token where the message goes.
local function Community(id, window)
    filters.CHAT_MSG_COMMUNITIES_CHANNEL(nil, "CHAT_MSG_COMMUNITIES_CHANNEL", "|Kv12|k", "小明", "", "1. Community:5:1", "", "", 0, 8, "", 0, id, "guid-2")
    ;(window or ChatFrame1):AddMessage("12:31 [1. Guildies] |HplayerCommunity:小明:57:1:" .. id .. ":15|h[|cffc69b6d小明|r]|h: |Kv12|k", 1, 1, 1)
end
Community(555600)
Check("a community channel's line goes out with a hole for its message, and where the text block is", Frames(), {
    "B | -2 | 20 | 132 | 154 | 1\n1 | 12:31 [1. Guildies] [|cffc69b6d小明|r]:  | " .. HOLE .. " | ffffff | 小明",
})
Check("and the text block shows the token under the line's number", InBlock(), "// <number> / |Kv12|k //")
-- A line hidden during a fight goes to the text block whole, as the window words it: the
-- line is one hole, and nothing is told of its kind or its speaker. It can be joined to
-- other text, not read, so not compared either: one that follows a hidden line from
-- another window may be that window's copy of it, and is marked (2) for the companion,
-- which reads both, to tell. What a player wrote comes with the game's lineID to read: by
-- that it is no copy of a line without one, and its own copy in another window is left out.
setmetatable(SECRET, { __concat = function(a, b) return (a == SECRET and "?" or a) .. (b == SECRET and "?" or b) end })
ChatFrame1:AddMessage(SECRET, 1, 0.5, 1)
ChatFrame3:AddMessage(SECRET, 1, 0.5, 1)
ChatFrame1:AddMessage(SECRET, SECRET, SECRET, SECRET)
ChatFrame1:AddMessage("a line that can be read", 1, 1, 1)
ChatFrame3:AddMessage(SECRET, 1, 1, 1)
local values = { SECRET, SECRET, [11] = 9001 }
ChatFrame1:AddMessage(SECRET, 1, 1, 1, 1, nil, nil, "CHAT_MSG_SAY", values)
ChatFrame3:AddMessage(SECRET, 1, 1, 1, 1, nil, nil, "CHAT_MSG_SAY", values)
Check("a hidden line is one hole, in the window's color if that is told, marked where it may repeat the one before, and sent once by its lineID", Frames(), {
    "1 |  | " .. HOLE .. " | ff80ff | ",
    "2 |  | " .. HOLE .. " | ff80ff | \n1 |  | " .. HOLE .. " | ffffff | \n0 |  | a line that can be read | ffffff | \n"
        .. "1 |  | " .. HOLE .. " | ffffff | \n1 |  | " .. HOLE .. " | ffffff | ",
})
-- Of the lines waiting for the text block, the newest goes first.
Check("which the text block fills with the line as the window words it", InBlock(),
    "// <number> / ? //\n// <number> / ? //\n// <number> / ? //\n// <number> / ? //\n// <number> / ? //")
Check("and the probe counts them", ns.KeptLines(), "Lines hidden from addons: 5 shown by the text block and 3 not; 1 more left out as copies, by the game's number for them")
-- Where the block is was told with the first line; it is told again after a while.
NaiMaSpeakDB.sourceWindow, clock = "Pick", clock + 5
Community(555601, ChatFrame2)
Check("a chosen window's line has the hole where the window shows the token", Frames(), {
    "B | -2 | 20 | 132 | 154 | 1\n1 | 12:31 [1. Guildies] [|cffc69b6d小明|r]:  | " .. HOLE .. " | ffffff | 小明",
})
Check("which the text block shows", InBlock(), "// <number> / |Kv12|k //")
Check("a hole a player types is no hole", ns.Markup("a" .. HOLE .. "b"), "ab")
NaiMaSpeakDB.sourceWindow = ""
-- The made-up lines of /tr /hidden take the same way.
SlashCmdList.NAIMASPEAK("/hidden")
local demo = Frames()
Check("/tr /hidden sends a whisper, once for the two windows that show it, then five more lines, the last of them from two windows",
    { demo[1], #table.concat(demo, "\n"):gsub("[^\n]+", ""), demo[#demo]:match("\n(2 [^\n]*)$"), ns.KeptLines():match("(%d+) more") },
    { "1 |  | " .. HOLE .. " | ff80ff | ", 6, "2 |  | " .. HOLE .. " | 40ff40 | ", "2" })
local long = table.concat(blockShown, "\n"):match("%[Instance Leader%][^\n]*")
Check("one of them as long as chat allows", { #long:match(": (.*)\239\191\187$"), long:sub(-11, -4) }, { 255, "g, done." })
blockShown = {}
-- The strip shows its last lines again while nothing new waits, and with such a line the
-- text block shows again what goes in its holes, for a companion that was not looking.
numbered, ns.db.repeatLines = true, 1
Community(555602)
-- The strip shows the line, the text block takes it down, the strip repeats the line.
for _ = 1, 3 do table.remove(timers, 1)() end
local number = frames[#frames]:match("(%d+)$")
Check("the text block shows a line again when the strip repeats it, under the line's number", InBlock(true),
    "// " .. number .. " / |Kv12|k //\n// " .. number .. " / |Kv12|k //")
numbered, ns.db.repeatLines = false, 0
Frames()
Check("the probe says how the text block fares", ns.BlockState(), "Text block: ready; shown 16 times")

-- Markup helpers -----------------------------------------------------------------------

Check("Plain drops color codes only", ns.Plain("a|cff112233b|cnRED_FONT_COLOR:c|r|rd|x"), "abcd|x")
Check("MarkupIndex keeps codes at the cut with the part before", ns.MarkupIndex("|cff112233ab|rcd", 2), 15)

-- Links ---------------------------------------------------------------------------------

Chat("CHAT_MSG_SAY", "收|cffffffff|Hitem:4338::::::::60:::::|h[魔紋布]|h|r 和 |cffffff00|Hquest:681:37|h[[37] 激流堡符印]|h|r")
Chat("CHAT_MSG_SAY", "|cffffffff|Hitem:9999::::|h[不明之物]|h|r")
Check("a link is named as this client names the thing, where the game knows it", Frames(), {
    "1 | [Bob] says:  | 收|cffffffff[Mageweave Cloth]|r 和 |cffffff00[[37] Stromgarde Badges]|r | ffffff | Bob",
    "1 | [Bob] says: |cffffffff | [不明之物]|r | ffffff | Bob",
})

-- A link the game names a moment later: the line reads differently when the strip
-- repeats it, under the same number.
numbered, ns.db.repeatLines = true, 1
Chat("CHAT_MSG_SAY", "|cffffffff|Hitem:7777::::|h[符文布]|h|r")
itemNames[7777] = "Runecloth"
table.remove(timers, 1)()
Check("the line goes out as it is, and is repeated with the name once the game has it",
    { frames[1]:match("(%[[^%[]-%])|r"), frames[2]:match("(%[[^%[]-%])|r"), tostring(frames[1]:match("%d+$") == frames[2]:match("%d+$")) },
    { "[符文布]", "[Runecloth]", "true" })
numbered, ns.db.repeatLines, frames = false, 0, {}
Frames()

-- The game's panels over a chat window --------------------------------------------------

-- A frame by its left, bottom, width and height, at a scale.
local function Box(left, bottom, width, height, scale, hidden)
    return {
        IsVisible = function() return not hidden end,
        GetRect = function() return left, bottom, width, height end,
        GetEffectiveScale = function() return scale or 1 end,
    }
end
local chat = Box(30, 30, 400, 150)
local panels = {}
Check("no panel is open, on a client that keeps none", ns.Covered(chat), false)
function GetUIPanel(place) return panels[place] end
Check("no panel is open", ns.Covered(chat), false)
panels.left = Box(20, 200, 350, 420)
Check("a panel above the chat window", ns.Covered(chat), false)
panels.left = Box(20, 170, 350, 420)
Check("a panel reaching into it", ns.Covered(chat), true)
panels.left = Box(40, 340, 700, 840, 0.5)
Check("a panel at another scale is measured in the same units", ns.Covered(chat), true)
panels.left = Box(40, 400, 700, 840, 0.5)
Check("and so is one that stays clear", ns.Covered(chat), false)
panels.left = Box(20, 170, 350, 420, 1, true)
Check("a closed panel", ns.Covered(chat), false)
panels.left, panels.fullscreen = nil, Box(500, 300, 600, 400)
Check("a panel that takes the whole screen, itself elsewhere", ns.Covered(chat), true)
panels.fullscreen, WorldMapFrame = nil, Box(500, 300, 600, 400)
Check("a map the game does not keep as a panel, elsewhere", ns.Covered(chat), false)
WorldMapFrame.BlackoutFrame = Box(0, 0, 1366, 768)
Check("the same with the rest of the screen darkened", ns.Covered(chat), true)
WorldMapFrame = nil
Check("a chat window that is not shown is not asked about", ns.Covered(Box(30, 30, 400, 150, 1, true)), false)
GetUIPanel = nil
-- The store cannot be measured, only asked whether it is open: the old one and the new.
local store = false
function StoreFrame_IsShown() return store == "old" end
CatalogShopInboundInterface = { IsShown = function() return store == "new" end }
Check("the store is closed", ns.Covered(chat), false)
store = "old"
Check("the store is open", ns.Covered(chat), true)
store = "new"
Check("the newer store is open", ns.Covered(chat), true)
StoreFrame_IsShown, CatalogShopInboundInterface = nil, nil
Check("a layout record ends with whether a panel lies over the window",
    { ns.LayoutRecord("Pick\31", true, 1, 2, 3, 4, 14, true), ns.LayoutRecord("Pick", false, 1, 2, 3, 4, 14, false) },
    { "Pick\0311\0311\0312\0313\0314\03114\0311", "Pick\0310\0311\0312\0313\0314\03114\0310" })

-- The strip's queue ----------------------------------------------------------------------

ns.SendToStrip("0\t\tfirst")
ns.SendToStrip("0\t\tsecond")
ChatFrame2.scripts.OnMouseWheel(nil, 1)
ChatFrame2.scripts.OnMouseWheel(nil, 1)
ChatFrame1.scripts.OnMouseWheel(nil, -1)
ns.SendToStrip("L\tolder", "L\t")
ns.SendToStrip("L\tnewer", "L\t")
Check("state jumps the queue and replaces older state of its kind", Frames(), {
    "0 |  | first",
    "L | newer\nS | General | -1\nS | Pick | 2\n0 |  | second",
})

-- Chat lines are numbered, and the last of them are shown again while nothing waits.
numbered, ns.db.repeatLines = true, 2
for _, text in ipairs({ "one", "two", "three" }) do Chat("CHAT_MSG_SAY", text) end
table.remove(timers, 1)()
local first = table.concat(frames, "\n")
local one, two, three = first:match("one.- | (%d+)\n.-two.- | (%d+)\n.-three.- | (%d+)$")
Check("chat lines end in numbers that start at the time of login and rise",
    { one:sub(1, 10), two - one, three - two }, { "1700000000", 1, 1 })
frames = {}
table.remove(timers, 1)()
table.remove(timers, 1)()
Check("the last lines are shown again, and again", { frames[1], frames[2] },
    { first:match("\n(.*)$"), first:match("\n(.*)$") })
ns.SendToStrip("0\t\tnew")
table.remove(timers, 1)()
Check("a new line goes first", frames[3], "0 |  | new")
numbered, ns.db.repeatLines, frames = false, 0, {}
Frames()

local symbols = encode(7, "hi")
Check("a frame fills the strip", #symbols, ns.STRIP.cols * ns.STRIP.rows)
Check("and starts with the sync blocks", table.concat({ symbols[1], symbols[2], symbols[3] }, ","), "51,15,60")
Check("the strip is drawn at half brightness, HDR or not", ns.StripBrightness(), 0.5)

-- Buttons and slash commands -------------------------------------------------------------

local slash = SlashCmdList.NAIMASPEAK
slash("")
slash("/g sure, I can heal")
slash("/w Ann on my way")
slash("help me please")
Check("replies and the button go to the companion", Frames(), {
    "C | reply",
    "R | help me please\nR | on my way\nR | sure, I can heal",
})
Check("and the chat box reopens on the target", opened, { "/g ", "/w Ann ", "" })

printed = {}
slash("/g")
slash("/w Ann")
Check("a target with nothing to say is refused", #printed, 2)
Check("nothing was sent for it", Frames(), {})

slash("/test 2")
Check("counted test lines go to the overlay", Frames(), { "1 | [Test]:  | 一 (Translate test) | ffffff | Test\n1 | [Test]:  | 二 (Translate test) | ffffff | Test" })
slash("/TEST")
Check("the plain test line goes to the overlay too", Frames(), { "1 | [Test]:  | 大家好，今天一起打副本嗎？ (Translate test) | ffffff | Test" })
Check("and nothing is said in chat", #said, 0)

local target = "小明"
function UnitName(unit) return unit == "target" and target or nil end
slash("/name")
slash("/name 黑熊 Lz")
target = nil
printed = {}
slash("/NAME")
Check("a name to explain: the target's, or one typed", Frames(), { "N |  |  | ffffff | 小明", "N |  |  | ffffff | 黑熊 Lz" })
Check("with neither, it asks whose", #printed, 1)

-- A tab kept empty ---------------------------------------------------------------

local function Undo(name) ns.db.emptyWindow = name end
local function Settle() while #timers > 0 do table.remove(timers, 1)() end end
-- Stepping through the options to "Pick" passes "General", which shows chat.
ChatFrame1.messageTypeList = { "SAY" }
ChatFrame2:AddMessage("an old line")
local before = #ChatFrame2.added
popup = nil
ns.db.emptyWindow = "General"
ns.EmptyChosen(Undo)
ChatFrame1:AddMessage("passing by")
ns.db.emptyWindow = "Pick"
ns.EmptyChosen(Undo)
Check("a tab is not emptied the moment it is chosen", #ChatFrame2.added, before)
Settle()
Check("a tab passed on the way is left alone, and not asked about", tostring(#ChatFrame1.added > 0) .. " " .. tostring(popup), "true nil")
Check("a tab chosen to be kept empty is emptied once the choice has stood", #ChatFrame2.added, 0)
ChatFrame2:AddMessage("Total time played: 3 days")
ChatFrame1:AddMessage("hello")
Check("and so is every line added to it", #ChatFrame2.added, 0)
Check("other tabs keep theirs", ChatFrame1.added[#ChatFrame1.added][1], "hello")
Frames()
ns.db.sourceWindow = "Pick"
ChatFrame2:AddMessage("[Guild] [Bob]: 副本缺補", 0.25, 1, 0.25)
ns.db.sourceWindow = ""
Check("its lines can still be picked for the overlay", Frames(), { "1 | [Guild] [Bob]:  | 副本缺補 | 40ff40 | " })
ns.db.sourceWindow = "Pick"
ChatFrame2:AddMessage("Total time played: 5 |4day:days;, 1 |4hour:hours;, 21 |4minute:minutes;, 1 |4second:seconds;", 1, 1, 0)
ChatFrame2:AddMessage("21 |4день:дня:дней;, 3 |4час:часа:часов;, 12 |4минута:минуты:минут;", 1, 1, 0)
ns.db.sourceWindow = ""
Check("a word that goes with a number takes the form for it, as in the answer to /played", Frames(),
    { "0 |  | Total time played: 5 days, 1 hour, 21 minutes, 1 second | ffff00 | \n0 |  | 21 день, 3 часа, 12 минут | ffff00 | " })

ns.db.emptyWindow = "General"
ns.EmptyChosen(Undo)
Settle()
ChatFrame1:AddMessage("still here")
ChatFrame2:AddMessage("gone")
Check("a tab set to show chat is kept until the player agrees, and the one before stays empty",
    { ChatFrame1.added[#ChatFrame1.added][1], #ChatFrame2.added }, { "still here", 0 })
popup.dialog.OnCancel(nil, popup.data)
ChatFrame1:AddMessage("and here")
Check("refusing puts the options back on the tab kept before", ns.db.emptyWindow .. " " .. ChatFrame1.added[#ChatFrame1.added][1], "Pick and here")
ns.db.emptyWindow = "General"
ns.EmptyChosen(Undo)
Settle()
popup.dialog.OnAccept(nil, popup.data)
Check("agreeing empties it", #ChatFrame1.added, 0)
ns.db.emptyWindow = "Gone"
ns.EmptyChosen(Undo)
Settle()
ChatFrame1:AddMessage("kept")
Check("a tab that no longer exists empties none", #ChatFrame1.added, 1)
ns.db.emptyWindow = ""
ns.EmptyChosen(Undo)
Settle()

-- A new empty tab -----------------------------------------------------------------

local cleared = {}
function FCF_OpenNewWindow(name)
    NUM_CHAT_WINDOWS = 3
    ChatFrame3 = ChatWindow()
    ChatFrame3.RemoveAllMessageGroups = function() cleared[#cleared + 1] = "types" end
    ChatFrame3.RemoveAllChannels = function() cleared[#cleared + 1] = "channels" end
    tabNames[3] = name
    return ChatFrame3
end
local _, problem = ns.NewEmptyTab("Overlay")
Check("with every chat window in use, no tab is made", problem:match("^All 2 chat windows") ~= nil, true)
printed, popup = {}, nil
ns.AskNewEmptyTab(function() end)
Check("nor is its name asked for", tostring(popup) .. " " .. #printed, "nil 1")
ChatFrame2.isDocked = false
ChatFrame2.IsShown = function() return false end
_, problem = ns.NewEmptyTab("  ")
Check("a tab needs a name", problem, "The tab needs a name.")
-- The popup asks for the name, offering one; the player types another.
local typed, made
local dialog = { editBox = { SetText = function(_, text) typed = text end, HighlightText = function() end, GetText = function() return typed end } }
ns.AskNewEmptyTab(function(name) made = name end)
popup.dialog.OnShow(dialog)
Check("a name is offered", typed, "Translated")
typed = " Overlay "
popup.dialog.OnAccept(dialog, popup.data)
Check("a free chat window becomes a tab of the name typed that shows nothing",
    { made, tabNames[3], table.concat(cleared, " ") }, { "Overlay", "Overlay", "types channels" })
printed = {}
popup.dialog.OnAccept(dialog, popup.data)
Check("a second tab of that name is not made", printed[1]:match("There is already a tab named \"Overlay\"") ~= nil, true)

-- The minimap button ----------------------------------------------------------------

-- Where the strip is drawn ----------------------------------------------------------------

local function Origin(place)
    NaiMaSpeakDB.stripPosition = place or NaiMaSpeakDB.stripPosition
    local left, top = ns.StripOrigin()
    return left .. "," .. top
end
Check("the strip starts in the top-left corner", Origin("topleft"), "0,0")
local right, bottom = 1920 - ns.STRIP.cols * ns.STRIP.block, 1080 - (ns.STRIP.rows + 1) * ns.STRIP.block
Check("or sits in another corner of a 1920x1080 screen, clear of a window's rounded bottom corners",
    Origin("topright") .. " " .. Origin("bottomleft") .. " " .. Origin("bottomright"),
    right .. ",0 16," .. (bottom - 16) .. " " .. (right - 16) .. "," .. (bottom - 16))
fullscreen = true
Check("and right in the corner in fullscreen", Origin("bottomleft") .. " " .. Origin("bottomright"),
    "0," .. bottom .. " " .. right .. "," .. bottom)
fullscreen = false
ns.KeepStripAt(300.4, 99.6)
Check("or where it was dragged, on whole pixels", Origin(), "300,100")
ns.KeepStripAt(40, bottom - 60)
Check("a strip dropped near the bottom", Origin(), "40," .. (bottom - 60))
local screen = GetPhysicalScreenSize
function GetPhysicalScreenSize() return 3840, 2160 end
Check("is as near the bottom on a screen twice the size, twice as far in",
    Origin(), "80," .. (2160 - (ns.STRIP.rows + 1) * ns.STRIP.block - 120))
function GetPhysicalScreenSize() return 1280, 720 end
ns.KeepStripAt(1280, 0)
GetPhysicalScreenSize = screen
Check("and one dropped past the edge stays on the screen", Origin(), right .. ",0")
NaiMaSpeakDB.stripPosition = "topleft"

Frames()
ns.OptionsMenu()
Check("without the game's menus, the options menu shows the companion app's window", Frames(), { "C | settings" })
local entries = {}
MenuUtil = {
    CreateContextMenu = function(_, fill)
        fill(nil, { CreateTitle = function() end, CreateButton = function(_, text, click) entries[text] = click end })
    end,
}
ns.OptionsMenu()
entries["App Options"]()
Check("the options menu shows the companion app's window", Frames(), { "C | settings" })
printed = {}
entries["AddOn Options"]()
Check("and opens the addon's options, or says there are none", #printed, 1)
local angles = {}
for _, at in ipairs({ { 1, 0 }, { 0, 1 }, { -1, 0 }, { 0, -1 } }) do angles[#angles + 1] = ns.AngleRound(10, 10, 10 + at[1], 10 + at[2]) end
Check("the button follows the pointer round the minimap", table.concat(angles, " "), "0 90 180 270")

local toc = assert(io.open(ADDON .. "NaiMaSpeak.toc")):read("*a")
Check("the .toc and Core.lua name the same version", toc:match("## Version: (%S+)"), ns.VERSION)

Check("SLASH aliases", SLASH_NAIMASPEAK1 .. " " .. SLASH_NAIMASPEAK2, "/tr /nms")
local numbers = {}
for _, n in ipairs({ 1, 9, 10, 11, 20, 21, 99 }) do numbers[#numbers + 1] = ns.ChineseNumber(n) end
Check("Chinese numbers", table.concat(numbers, " "), "一 九 十 十一 二十 二十一 九十九")

-- The demo ----------------------------------------------------------------------------------

-- In the game the main chat window is the first.
Frames()
local main = DEFAULT_CHAT_FRAME
DEFAULT_CHAT_FRAME = ChatFrame1
ChatFrame1:Clear()
ns.Demo()
local demo = table.concat(Frames(), "\n")
DEFAULT_CHAT_FRAME = main
Check("the demo's lines reach the overlay as chat does", demo:match("^[^\n]*"),
    "1 | [1. General - Undercity] [奶茶 半糖]:  | 血色修道院 教堂 缺坦缺DD 有補 來的密我 | ffbfbf | 奶茶 半糖")
Check("all of them, the one without Chinese too", select(2, demo:gsub("[^\n]+", "")), 12)
Check("and are added to the chat window with their links", ChatFrame1.added[1][1]:match("|Haddon.*$"),
    "|Haddon:NaiMaSpeak:T:1073741826|h|cff66ccff[T]|r|h|Haddon:NaiMaSpeak:E:1073741826|h|cff66ccff[?]|r|h"
        .. "|Haddon:NaiMaSpeak:N:1073741826|h|cff66ccff[?N]|r|h")

-- The links panel ------------------------------------------------------------------------

-- The overlay cannot be clicked, so the players and the links of the chat sent to it
-- are listed in a panel of the game's own, the latest last.
local function Listed(count)
    local last = {}
    for i = math.max(#panel.lines - count + 1, 1), #panel.lines do last[#last + 1] = panel.lines[i] end
    return last
end
NaiMaSpeakDB.sourceWindow = ""
local cloth, badges = "|cffffffff|Hitem:4338::::::::60:::::|h[魔紋布]|h|r", "|cffffff00|Hquest:681:37|h[[37] 激流堡符印]|h|r"
Chat("CHAT_MSG_SAY", "收 " .. cloth .. " 和 " .. badges)
Check("the links of a chat line are listed in their colors", Listed(2), { cloth, badges })
local again = cloth:gsub(":60:", ":70:")
local said = Chat("CHAT_MSG_SAY", again .. " |Haddon:NaiMaSpeak:T:5|h[T]|h |Hchannel:channel:2|h[2. Trade]|h")
Check("a thing linked again is listed once, where it last came up; the addon's links and channels are not listed",
    Listed(2), { badges, again })
NaiMaSpeakDB.linksTab = "names"
ns.PlaceLinks()
local bob = "|Hplayer:Bob:" .. said .. ":SAY|h[|cff3fc7ebBob|r]|h"
Check("the speaker is on the other tab, as the link the game makes of a name, in the color the name had in an earlier line", Listed(1), bob)
panel.scripts.OnHyperlinkClick(panel, "player:Bob:7:SAY", "[Bob]", "LeftButton")
Check("without the game's own frame for links, a clicked link is handed to the game", { followed[1], ns.linksSource },
    { "player:Bob:7:SAY LeftButton", "shown, clicks taken by the addon, unlocked, Edit Mode: none (no Edit Mode on this client)" })
corner.scripts.OnMouseUp()
Check("a panel let go of stays where it is and as large, and its corner shows",
    { NaiMaSpeakDB.linksAt.left, NaiMaSpeakDB.linksAt.top, linksFrame.size[1], linksFrame.size[2], linksFrame.at[4], linksFrame.at[5], tostring(corner.shown) },
    { 300, 400, 250, 120, 300, 400, "true" })
NaiMaSpeakDB.linksLocked = true
ns.PlaceLinks()
Check("locked in the options, it has no corner to resize it by", { tostring(corner.shown), ns.linksSource:match("(%a+), Edit Mode") }, { "false", "locked" })
NaiMaSpeakDB.linksLocked = false
-- A copied chat window's lines hold the game's own links.
NaiMaSpeakDB.sourceWindow = "Pick"
local ann = "|Hplayer:Ann:9:SAY|h[|cff3fc7ebAnn|r]|h"
ChatFrame2:AddMessage("12:40 " .. ann .. " says: 賣 " .. cloth, 1, 1, 1)
Check("a copied window's line gives the speaker's link", Listed(1), ann)
-- The answer to /who names the player in another kind of link than a community channel's, and in no color.
local cid = "|HplayerCommunity:Cid:57:1:17:15|h[|cffc69b6dCid|r]|h"
ChatFrame2:AddMessage("|Hplayer:Cid|h[Cid]|h: Level 60 Orc Warrior - Orgrimmar", 1, 1, 0)
ChatFrame2:AddMessage("12:41 " .. cid .. ": hi", 1, 1, 1)
ChatFrame2:AddMessage("|Hplayer:Ann|h[Ann]|h: Level 60 Orc Mage - Orgrimmar", 1, 1, 0)
Check("a player is listed once whatever the kind of link, where they last came up, and in the color they came up in",
    Listed(3), { bob, cid, "|Hplayer:Ann|h[|cff3fc7ebAnn|r]|h" })
ns.handlers.PLAYER_ENTERING_WORLD(false, true)
Check("the tab last opened is kept through a reload", NaiMaSpeakDB.linksTab, "names")
NaiMaSpeakDB.sourceWindow = ""
ns.handlers.PLAYER_ENTERING_WORLD(true, false)
Check("a login starts on the tab of links, with those of the copied window's message", { NaiMaSpeakDB.linksTab, Listed(1)[1] }, { "links", cloth })
ns.NoteLinks(SECRET)
printed = {}
SlashCmdList.NAIMASPEAK("/links")
Check("/tr /links hides the panel", { ns.linksSource:match("^%a+"), printed[1]:match("The links panel.*") }, { "hidden", "The links panel is hidden." })
SlashCmdList.NAIMASPEAK("/links")
Check("and shows it again", ns.linksSource:match("^%a+"), "shown")
Frames()

-- The old addon, named Translate ---------------------------------------------------------------

local loaded, disabled = { Translate = "Nai Ma Speak" }, {}
C_AddOns = {
    GetAddOnMetadata = function(name) return loaded[name] or error("Invalid AddOn name") end,
    IsAddOnLoaded = function(name) return loaded[name] ~= nil end,
    DisableAddOn = function(name) disabled[#disabled + 1] = name end,
}
TranslateDB = { repeatLines = 20 }
printed = {}
ns.RetireOld()
Check("the old addon is turned off and its settings taken over", { disabled[1], NaiMaSpeakDB.repeatLines, #printed }, { "Translate", 20, 1 })
loaded, disabled = { Translate = "Translate" }, {}
ns.RetireOld()
loaded = {}
ns.RetireOld()
Check("another addon of that name, or none, is left alone", #disabled, 0)
C_AddOns, TranslateDB, NaiMaSpeakDB.repeatLines = nil, nil, 50

if failures > 0 then
    print(failures .. " failed")
    os.exit(1)
end
print("addon tests passed")
