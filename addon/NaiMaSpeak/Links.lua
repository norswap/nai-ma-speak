local _, ns = ...

-- The links panel: what can be clicked in the chat, where it can be clicked.
--
-- The companion's overlay lies over the chat window and lets the mouse through, so a
-- link in a chat line cannot be clicked there. This panel lists the links of the lines
-- sent to the overlay, the latest at the bottom, on two tabs: the links to things (items,
-- quests, spells, achievements and the like), and the players who spoke or were named.
-- The game starts on the first; the tab last opened is kept through a reload.
-- A link here is the game's own, on a frame of the game's own kind for text with links,
-- whose handler takes the click. So it does what it does in a chat window: a click shows
-- the item or starts a whisper, a shift-click puts the link or the name in the chat box,
-- a right-click on a player opens the menu.
--
-- The panel is dragged by its top row and resized by its bottom right corner, unless
-- the options lock it. While the game's Edit Mode is open it is moved and resized
-- either way, and dragged by any part of it.
--
-- Links in text the game keeps from addons are not listed: the addon cannot read them.
-- The list is this session's; it is not saved.

local KEEP = 200 -- links kept on each tab
local WIDTH, HEIGHT, HEADER = 220, 180, 20
local LEAST_WIDTH, LEAST_HEIGHT = 140, 60
local TAB = 56 -- a tab's width
local BEHIND = 0.35 -- how much darker than the list the top row is, but for the tab in front
local GRIP = "Interface\\ChatFrame\\UI-ChatIM-SizeGrabber-"
local BESIDE = 28 -- pixels right of the chat window: clear of the buttons that may stand there
local TABS = {
    { key = "links", label = "Links", empty = "Items, quests and other links in chat are listed here." },
    { key = "names", label = "Names", empty = "Players who speak or are named in chat are listed here." },
}
-- Kinds of link that name a player, and the kind each is listed as: one player comes up
-- under several, a community channel's link not being that of /who's answer.
local NAMES = { player = "player", playerGM = "player", playerCommunity = "player", BNplayer = "BNplayer", BNplayerCommunity = "BNplayer" }
-- Kinds that are not listed: this addon's own links, and a channel's name.
local SKIP = { addon = true, channel = true }

local lists = { names = {}, links = {} } -- each link's key, its color, what it reads and its text, oldest first
local frame, header, messages, grip
local buttons = {}
local moveSource, followSource
local editing = false -- the game's Edit Mode is open

-- Writes the tab's links into the panel, where it was scrolled to.
local function Refresh()
    if not (frame and frame:IsShown()) then return end
    local offset = messages:GetScrollOffset()
    messages:Clear()
    for _, tab in ipairs(TABS) do
        local chosen = tab.key == ns.db.linksTab
        local button = buttons[tab.key]
        button.label:SetTextColor(1, chosen and 1 or 0.82, chosen and 1 or 0)
        button.back:SetShown(not chosen)
        button.base:SetShown(not chosen)
        for _, side in ipairs(button.sides) do side:SetShown(chosen) end
        if chosen then
            if #lists[tab.key] == 0 then messages:AddMessage(tab.empty, 0.6, 0.6, 0.6) end
            for _, link in ipairs(lists[tab.key]) do messages:AddMessage(link.text) end
        end
    end
    messages:SetScrollOffset(offset)
end

-- Takes note of the links in a chat line as the game wrote it. A player or a thing is
-- listed once, where it last came up, and in a color if it ever came up in one: a name
-- stays in its class's color when /who answers with it in none.
function ns.NoteLinks(text)
    if ns.IsSecret(text) or type(text) ~= "string" then return end
    local found, at = false, 1
    while true do
        local first, last, data, reads = text:find("|H(.-)|h(.-)|h", at)
        if not first then break end
        at = last + 1
        local kind = data:match("^[^:]+")
        if kind and not SKIP[kind] then
            -- The color a link is written in comes before it, and ends after it.
            local before = text:sub(math.max(first - 40, 1), first - 1)
            local color = before:match("|c%x%x%x%x%x%x%x%x$") or before:match("|cn[^:|]*:$") or ""
            local list = lists[NAMES[kind] and "names" or "links"]
            -- What the link is to: its kind and the name or number after it. What follows
            -- differs from one line to the next.
            local to = data:match("^[^:]+:([^:]*)")
            local key = to and (NAMES[kind] or kind) .. ":" .. to or data
            for i, link in ipairs(list) do
                if link.key == key then
                    -- The link is the latest, in the color it had before if it has none now.
                    if (link.color .. link.reads):find("|c", 1, true) and not (color .. reads):find("|c", 1, true) then
                        color, reads = link.color, link.reads
                    end
                    table.remove(list, i)
                    break
                end
            end
            local shown = color .. "|H" .. data .. "|h" .. reads .. "|h" .. (color ~= "" and "|r" or "")
            list[#list + 1] = { key = key, color = color, reads = reads, text = shown }
            if #list > KEEP then table.remove(list, 1) end
            found = true
        end
    end
    if found then Refresh() end
end

-- Hands a clicked link to the game, as a chat window does: for a client without the
-- game's own frame for this.
local function Follow(_, link, text, button)
    SetItemRef(link, text, button, DEFAULT_CHAT_FRAME)
end

-- Stands in for the tooltip the game's frame shows a link in under the mouse; a chat
-- window shows none until a link is clicked, and not every link has one.
local NO_TOOLTIP = setmetatable({}, { __index = function() return function() end end })

-- Whether the panel can be moved and resized now.
local function Free()
    return editing or not ns.db.linksLocked
end

-- Puts the panel where it was dropped and as large as it was made, or beside the chat
-- window the overlay is on, as high as that window.
local function Place()
    local at = ns.db.linksAt
    local window = ns.ChatWindowNamed(ns.db.emptyWindow) or ChatFrame1
    window = window and (window.Background or window)
    frame:ClearAllPoints()
    if type(at) == "table" and at.left then
        frame:SetSize(at.width, at.height)
        frame:SetPoint("TOPLEFT", UIParent, "BOTTOMLEFT", at.left, at.top)
    elseif window then
        frame:SetWidth(WIDTH)
        frame:SetPoint("TOPLEFT", window, "TOPRIGHT", BESIDE, 0)
        frame:SetPoint("BOTTOMLEFT", window, "BOTTOMRIGHT", BESIDE, 0)
    else
        frame:SetSize(WIDTH, HEIGHT)
        frame:SetPoint("CENTER")
    end
    header:EnableMouse(Free())
    grip:SetShown(Free())
end

-- Ends a move or a resize: the panel stays where it is, also after a reload.
local function Drop()
    frame:StopMovingOrSizing()
    ns.db.linksAt = { left = frame:GetLeft(), top = frame:GetTop(), width = frame:GetWidth(), height = frame:GetHeight() }
    Place()
end

-- Lets the panel be dragged by this part of it.
local function Handle(part)
    part:RegisterForDrag("LeftButton")
    part:SetScript("OnDragStart", function()
        if Free() then frame:StartMoving() end
    end)
    part:SetScript("OnDragStop", function()
        if Free() then Drop() end
    end)
end

local function Build()
    frame = CreateFrame("Frame", "NaiMaSpeakLinks", UIParent)
    frame:SetFrameStrata("MEDIUM")
    frame:SetMovable(true)
    frame:SetResizable(true)
    frame:SetClampedToScreen(true)
    if frame.SetResizeBounds then frame:SetResizeBounds(LEAST_WIDTH, LEAST_HEIGHT) end
    local back = frame:CreateTexture(nil, "BACKGROUND")
    back:SetAllPoints()
    back:SetColorTexture(0, 0, 0, 0.5)

    -- The top row: the tabs and the button that closes the panel. The tab in front has
    -- a line round it and is open to the list below; the other, and the rest of the
    -- row, lie darker behind a line.
    header = CreateFrame("Frame", nil, frame)
    header:SetPoint("TOPLEFT")
    header:SetPoint("TOPRIGHT")
    header:SetHeight(HEADER)
    Handle(header)
    local function Dark(part)
        local dark = part:CreateTexture(nil, "BACKGROUND")
        dark:SetColorTexture(0, 0, 0, BEHIND)
        return dark
    end
    -- A thin line between two corners of a part, the first `x` further right.
    local function Line(part, from, to, x)
        local line = part:CreateTexture(nil, "BORDER")
        line:SetColorTexture(1, 1, 1, 0.3)
        line:SetSize(1, 1)
        line:SetPoint(from, x or 0, 0)
        line:SetPoint(to)
        return line
    end
    local rest = Dark(header)
    rest:SetPoint("TOPLEFT", #TABS * TAB, 0)
    rest:SetPoint("BOTTOMRIGHT")
    Line(header, "BOTTOMLEFT", "BOTTOMRIGHT", #TABS * TAB)
    for i, tab in ipairs(TABS) do
        local button = CreateFrame("Button", nil, header)
        button:SetSize(TAB, HEADER)
        button:SetPoint("TOPLEFT", (i - 1) * TAB, 0)
        button.back = Dark(button)
        button.back:SetAllPoints()
        button.base = Line(button, "BOTTOMLEFT", "BOTTOMRIGHT")
        button.sides = {
            Line(button, "TOPLEFT", "TOPRIGHT"), Line(button, "TOPLEFT", "BOTTOMLEFT"), Line(button, "TOPRIGHT", "BOTTOMRIGHT"),
        }
        local over = button:CreateTexture(nil, "HIGHLIGHT")
        over:SetAllPoints()
        over:SetColorTexture(1, 1, 1, 0.1)
        button.label = button:CreateFontString(nil, "OVERLAY", "GameFontNormalSmall")
        button.label:SetPoint("CENTER")
        button.label:SetText(tab.label)
        button:SetScript("OnClick", function()
            ns.db.linksTab = tab.key
            messages:SetScrollOffset(0)
            Refresh()
        end)
        Handle(button)
        buttons[tab.key] = button
    end
    local close = CreateFrame("Button", nil, header, "UIPanelCloseButton")
    close:SetSize(HEADER, HEADER)
    close:SetPoint("TOPRIGHT")
    close:SetScript("OnClick", function()
        ns.db.linksShown = false
        ns.PlaceLinks()
        ns.Print("The links panel is hidden. The Links button and /tr /links show it again, and so do the options.")
    end)

    -- A name that addon code puts in the chat box cannot be sent with every command
    -- (/invite, for one, is refused); what the game's handler puts there can.
    local made, own = pcall(CreateFrame, "ScrollingMessageFrame", nil, frame, "InlineHyperlinkFrameTemplate")
    if made and own then
        messages, followSource = own, "the game"
        messages.tooltipFrame = NO_TOOLTIP
    else
        messages, followSource = CreateFrame("ScrollingMessageFrame", nil, frame), "the addon"
        messages:SetHyperlinksEnabled(true)
        messages:SetScript("OnHyperlinkClick", Follow)
    end
    messages:SetPoint("TOPLEFT", 6, -HEADER - 2)
    messages:SetPoint("BOTTOMRIGHT", -6, 6)
    messages:SetFontObject(ChatFontNormal)
    messages:SetJustifyH("LEFT")
    messages:SetFading(false)
    messages:SetMaxLines(KEEP)
    messages:EnableMouseWheel(true)
    messages:SetScript("OnMouseWheel", function(self, delta)
        if delta > 0 then self:ScrollUp() else self:ScrollDown() end
    end)

    -- The corner the panel is resized by: the list's own, so that it lies over the list.
    grip = CreateFrame("Button", nil, messages)
    grip:SetSize(16, 16)
    grip:SetPoint("BOTTOMRIGHT", frame)
    grip:SetNormalTexture(GRIP .. "Up")
    grip:SetHighlightTexture(GRIP .. "Highlight")
    grip:SetPushedTexture(GRIP .. "Down")
    grip:SetScript("OnMouseDown", function() frame:StartSizing("BOTTOMRIGHT") end)
    grip:SetScript("OnMouseUp", Drop)

    -- In Edit Mode the whole panel is a handle: its links are not clicked then.
    moveSource = ns.MoveInEditMode(frame, "Nai Ma Speak links panel",
        "Drag to move it, and its bottom right corner to resize it.", Drop, function(on)
            editing = on
            messages:EnableMouse(not on)
            header:EnableMouse(Free())
            grip:SetShown(Free())
        end)
end

-- Shows the panel or hides it, as the setting says. A failure must not reach whoever
-- changed the setting; /tr /probe tells of it.
function ns.PlaceLinks()
    local ok, problem = pcall(function()
        if not ns.db.linksShown then
            if frame then frame:Hide() end
            return
        end
        if not frame then Build() end
        Place()
        frame:Show()
        Refresh()
    end)
    local built = frame and (", clicks taken by " .. tostring(followSource) .. (ns.db.linksLocked and ", locked" or ", unlocked")
        .. ", Edit Mode: " .. tostring(moveSource)) or ""
    ns.linksSource = ok and ((ns.db.linksShown and "shown" or "hidden") .. built) or ("failed: " .. tostring(problem))
end

-- Shows the panel if it is hidden, and hides it if it is shown.
function ns.ToggleLinks()
    ns.db.linksShown = not ns.db.linksShown
    ns.PlaceLinks()
end

ns.InitLinks = ns.PlaceLinks

-- Entering the world for the first time since logging in, not after a reload.
ns.On("PLAYER_ENTERING_WORLD", function(loggedIn)
    if not loggedIn then return end
    ns.db.linksTab = TABS[1].key
    Refresh()
end)
