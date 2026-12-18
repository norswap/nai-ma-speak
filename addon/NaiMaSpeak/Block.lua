local _, ns = ...

-- The text block: how chat the game keeps from addons still reaches the companion.
--
-- The game draws some chat that an addon cannot read: a community channel's messages
-- come as tokens only the game can turn into text, and chat during a boss fight as
-- values an addon may pass on and show, but not look into. Such a line goes to the
-- pixel block with a hole (ns.HOLE) in place of each stretch that is kept back, and
-- those stretches are drawn here, beside the pixel block, for the companion to read
-- off the screen: a start character, the line's number, then each stretch after a hole
-- character, then an end character. The companion takes only a text that has it all:
-- the game's own picture shows around the block, and may hold what looks like glyphs.
-- The game wraps the text into rows, on a black bar as wide as the pixel block and,
-- for up to three rows, as high; a longer text makes it higher.
--
-- They are drawn in the code font (Code.ttf, written by tools/codefont.py), in which a
-- character's glyph is a pattern of blocks that spells its code point, so the companion
-- reads them exactly, without guessing at letter shapes. The addon never learns the
-- text and nothing comes back into the game.
--
-- A line is up for a moment, and again each time the strip repeats that line, for a
-- companion that was not looking the first time; with nothing to show the block is
-- gone. The companion is told where to look by a strip line: "B", then the block's
-- left, top, width and height in physical screen pixels from the strip's top-left
-- corner, and the side of a block of its glyphs in those pixels. A new line is shown
-- before the ones shown again.

local FONT = "Interface\\AddOns\\NaiMaSpeak\\Code.ttf"
local HOLE = "\239\191\188" -- U+FFFC, which stands for something left out of a text
local START, END = "\239\191\185", "\239\191\187" -- U+FFF9 and U+FFFB, which start and end an annotation
local PIXELS = 1 -- physical screen pixels per block side of a glyph
local GLYPH = 6 * PIXELS -- a glyph is 6 blocks high and wide
-- As wide as the pixel block, with at least PAD pixels beside the text: the game draws
-- it a pixel off where it is put. The game sets glyphs one pixel apart. As many rows as
-- hold the longest chat line as a chat window words it, with its time, channel and
-- speaker, and the room lost where the game wraps a row at a space.
local PAD = 2
local ROOM = 420 -- glyphs
local WIDTH = ns.STRIP.cols * ns.STRIP.block
local COLS = math.floor((WIDTH - 2 * PAD) / (GLYPH + 1))
local ROWS = math.ceil(ROOM / COLS)
local TEXT_WIDTH = COLS * (GLYPH + 1)
local LEFT = math.floor((WIDTH - TEXT_WIDTH) / 2) -- of the text in the block
local HEIGHT = ROWS * GLYPH
local LEAST = (ns.STRIP.rows + 1) * ns.STRIP.block -- the bar's least height: the pixel block's
local MARGIN = 2 -- pixels around the block that the companion is told to look at as well
local GAP = 4 -- pixels between the strip and the block
local SHOW_TIME = 0.5 -- seconds a line stays up; the companion looks several times a second
local MAX_QUEUE = 50
local LOAD_TIME, LOAD_TRIES = 1, 30 -- seconds between asking for the font, and how often
local TELL_TIME = 5 -- seconds between telling where the block is, for a companion started later

ns.HOLE = HOLE

local frame, text, least, loader
local ready, problem = false, "not asked for yet"
local queue, showing = {}, false -- the lines waiting, each its number and its text
local queued = {} -- their numbers
local newest = 0 -- the highest number shown so far
local told, toldAt -- the place last told to the companion, and when
local shown = 0

-- The block's top-left corner in physical screen pixels: above or below the strip,
-- whichever side has the room, its left or right edge in line with the strip's.
local function Origin()
    local width, height = GetPhysicalScreenSize()
    local left, top = ns.StripOrigin()
    local stripWidth, stripHeight = ns.STRIP.cols * ns.STRIP.block, (ns.STRIP.rows + 1) * ns.STRIP.block
    local below = top + stripHeight / 2 < height / 2
    local x = left + stripWidth / 2 < width / 2 and left or left + stripWidth - WIDTH
    local y = below and top + stripHeight + GAP or top - GAP - HEIGHT
    return math.max(math.min(x, width - WIDTH), 0), math.max(math.min(y, height - HEIGHT), 0), below
end

local function Place()
    local _, height = GetPhysicalScreenSize()
    local x, y, below = Origin()
    -- As for the strip: one unit of the frame is one screen pixel.
    frame:SetScale(768 / height)
    frame:ClearAllPoints()
    frame:SetPoint("TOPLEFT", UIParent, "TOPLEFT", x, -y)
    -- A short line sits against the strip.
    local side = below and "TOPLEFT" or "BOTTOMLEFT"
    text:ClearAllPoints()
    text:SetPoint(side, LEFT, 0)
    text:SetJustifyV(below and "TOP" or "BOTTOM")
    least:ClearAllPoints()
    least:SetPoint(side)
    local left, top = ns.StripOrigin()
    return table.concat({ "B", x - left - MARGIN, y - top - MARGIN, WIDTH + 2 * MARGIN, HEIGHT + 2 * MARGIN, PIXELS }, "\t")
end

local function Build()
    frame = CreateFrame("Frame", "NaiMaSpeakBlock", UIParent)
    frame:SetIgnoreParentScale(true)
    frame:SetFrameStrata("TOOLTIP")
    frame:SetSize(WIDTH, HEIGHT)
    frame:Hide()
    text = frame:CreateFontString(nil, "OVERLAY")
    text:SetWidth(TEXT_WIDTH)
    text:SetJustifyH("LEFT")
    text:SetWordWrap(true)
    if text.SetNonSpaceWrap then text:SetNonSpaceWrap(true) end
    if text.SetMaxLines then text:SetMaxLines(ROWS) end
    -- Dimmed like the strip, to be read whether or not the game's HDR output brightens it.
    local dim = ns.StripBrightness()
    text:SetTextColor(dim, dim, dim)
    -- A black bar the size of the pixel block, and black behind the text however many
    -- rows the game wraps it into: the addon may not measure text it cannot read, but
    -- may hang a texture on it.
    least = frame:CreateTexture(nil, "BACKGROUND")
    least:SetColorTexture(0, 0, 0, 1)
    least:SetSize(WIDTH, LEAST)
    local back = frame:CreateTexture(nil, "BACKGROUND")
    back:SetColorTexture(0, 0, 0, 1)
    back:SetWidth(WIDTH)
    local hung = pcall(function()
        back:SetPoint("TOPLEFT", text, "TOPLEFT", -LEFT, 0)
        back:SetPoint("BOTTOMLEFT", text, "BOTTOMLEFT", -LEFT, 0)
    end)
    if not hung then back:SetAllPoints(frame) end
end

-- Asks the game for the font. The game loads a font file only once a text on a frame
-- that is shown has asked for it, and has it a moment later: until then it answers no.
-- The block is hidden while it has nothing to show, so a text that shows nothing, on a
-- frame of its own, asks first.
local function Load()
    if ready then return true end
    if not frame then Build() end
    if not loader then
        local shown = CreateFrame("Frame", "NaiMaSpeakFont", UIParent)
        shown:SetSize(1, 1)
        shown:SetPoint("TOPLEFT")
        loader = shown:CreateFontString(nil, "BACKGROUND")
        loader:SetPoint("TOPLEFT")
        pcall(loader.SetFont, loader, FONT, GLYPH, "")
    end
    local ok, loaded = pcall(text.SetFont, text, FONT, GLYPH, "")
    ready = ok and loaded == true
    if ready then
        problem = nil
    else
        problem = ok and "the game has not loaded the font" or tostring(loaded)
    end
    return ready
end

local function Next()
    local line = table.remove(queue, 1)
    if not line then
        showing = false
        frame:Hide()
        return
    end
    queued[line.number] = nil
    local ok, failed = pcall(function()
        local place = Place()
        text:SetText(line.text)
        frame:Show()
        if place ~= told or GetTime() - toldAt >= TELL_TIME then
            told, toldAt = place, GetTime()
            ns.SendToStrip(place, "B\t")
        end
    end)
    if ok then shown = shown + 1 else problem = tostring(failed) end
    C_Timer.After(ok and SHOW_TIME or 0, Next)
end

-- Asks for the font, and keeps why it is not there.
local function Ask()
    local ok, loaded = pcall(Load)
    if not ok then problem = tostring(loaded) end
    return ok and loaded
end

-- Whether the text block can show a line: the font is loaded.
function ns.BlockReady()
    return ready
end

-- A line's number in three characters, each 15 bits of it counted from U+4E00, the
-- highest first: its thirteen digits would be most of a row.
local function Short(number)
    local rest, short = tonumber(number), ""
    for _ = 1, 3 do
        local code = 0x4E00 + rest % 32768
        short = string.char(224 + math.floor(code / 4096), 128 + math.floor(code / 64) % 64, 128 + code % 64) .. short
        rest = math.floor(rest / 32768)
    end
    return short
end

-- Shows the stretches of line `number` that the game keeps back, in the order of the
-- line's holes. They may be joined to other text, though not read. Returns whether the
-- line will be shown; one that already waits to be is not put in line twice.
function ns.ShowInBlock(number, ...)
    if not ns.BlockReady() then return false end
    if queued[number] then return true end
    local line = START .. Short(number)
    for i = 1, select("#", ...) do line = line .. HOLE .. select(i, ...) end
    if #queue >= MAX_QUEUE then queued[table.remove(queue).number] = nil end
    -- A line not shown before goes first: the overlay waits for it.
    local first = tonumber(number) > newest
    newest = math.max(newest, tonumber(number))
    table.insert(queue, first and 1 or #queue + 1, { number = number, text = line .. END })
    queued[number] = true
    if not showing then
        showing = true
        Next()
    end
    return true
end

-- How the text block fares, for /tr /probe.
function ns.BlockState()
    return "Text block: " .. (ready and "ready" or ("not in use: " .. tostring(problem))) .. "; shown " .. shown .. " times"
end

function ns.InitBlock()
    if not (C_Timer and C_Timer.NewTicker) then
        problem = "no timers on this client"
        return
    end
    -- Asked at once and until the game has it.
    local tries, ticker = 0, nil
    local function Try()
        tries = tries + 1
        if ticker and (Ask() or tries >= LOAD_TRIES) then ticker:Cancel() end
    end
    if not Ask() then ticker = C_Timer.NewTicker(LOAD_TIME, Try) end
end
