local _, ns = ...

-- Tells the companion where the chat windows are, so its overlay can sit on
-- one of them and hide while that window's tab is not selected, or while the
-- map or another of the game's panels lies over it.
--
-- One strip line: "L", a tab, then one record per chat window. Records are
-- separated by byte 30 and their fields by byte 31:
--   name, shown (1 or 0), left, top, width, height, font size, under a panel (1 or 0)
-- Lengths are physical screen pixels and positions are measured from the
-- strip's top-left corner, the one place of the game the companion can see.

local FIELD, RECORD = "\31", "\30"
local CHECK_TIME = 0.25 -- seconds between looks at the chat windows
local RESEND_TIME = 5   -- resend unchanged, for a companion started later

local function Round(value, step)
    return math.floor(value / step + 0.5) * step
end

-- Pure Lua, so it can be tested outside WoW.
function ns.LayoutRecord(name, shown, left, top, width, height, fontSize, covered)
    name = name:gsub("[%z\1-\31]", "")
    return table.concat({ name, shown and 1 or 0, left, top, width, height, fontSize, covered and 1 or 0 }, FIELD)
end

-- The game draws its own panels over the chat windows: the map, the character sheet,
-- the spellbook. The overlay is drawn over the whole game, so it would cover them, and
-- the companion is told of a chat window under one. The game keeps its open panels in
-- these places. The map is asked about by name too, should a client open it some other
-- way, and so is the dark frame it spreads over the rest of the screen while it is large.
local PANEL_PLACES = { "left", "center", "right", "doublewide", "fullscreen" }

-- The store is no panel, and an addon may not measure its window, only ask whether it
-- is open. The game has two stores and a function for each.
local function StoreOpen()
    return (StoreFrame_IsShown ~= nil and StoreFrame_IsShown() == true)
        or (CatalogShopInboundInterface ~= nil and CatalogShopInboundInterface.IsShown ~= nil
            and CatalogShopInboundInterface.IsShown() == true)
end

local function Visible(frame)
    return frame ~= nil and frame.IsVisible ~= nil and frame:IsVisible() == true
end

-- A visible frame's edges, in units that frames of different scales share.
local function Edges(frame)
    if not Visible(frame) then return end
    local left, bottom, width, height = frame:GetRect()
    if not left then return end
    local scale = frame:GetEffectiveScale()
    return left * scale, bottom * scale, (left + width) * scale, (bottom + height) * scale
end

function ns.Covered(area)
    local left, bottom, right, top = Edges(area)
    if not left then return false end
    local function Over(frame)
        local l, b, r, t = Edges(frame)
        return l ~= nil and l < right and r > left and b < top and t > bottom
    end
    -- The store's window is large; open, it is taken to lie over every chat window.
    if StoreOpen() then return true end
    if GetUIPanel then
        -- A panel that takes the whole screen may itself be smaller, with the rest darkened.
        if Visible(GetUIPanel("fullscreen")) then return true end
        for _, place in ipairs(PANEL_PLACES) do
            if Over(GetUIPanel(place)) then return true end
        end
    end
    return Over(WorldMapFrame) or Over(WorldMapFrame and WorldMapFrame.BlackoutFrame)
end

local function Describe()
    local _, screenHeight = GetPhysicalScreenSize()
    local stripLeft, stripTop = ns.StripOrigin()
    local records = {}
    for i = 1, NUM_CHAT_WINDOWS or 10 do
        local frame = _G["ChatFrame" .. i]
        local name, fontSize = FCF_GetChatWindowInfo(i)
        if frame and type(name) == "string" and name ~= "" and (frame:IsShown() or frame.isDocked) then
            -- The background reaches a little past the text area on every side.
            local area = frame.Background or frame
            local left, top = area:GetLeft(), area:GetTop()
            if left and top then
                -- At effective scale 1 the screen is 768 units tall.
                local pixels = area:GetEffectiveScale() * screenHeight / 768
                -- A panel that cannot be asked about is taken as not in the way.
                local asked, covered = pcall(ns.Covered, area)
                records[#records + 1] = ns.LayoutRecord(
                    name, frame:IsVisible(),
                    Round(left * pixels, 1) - stripLeft, Round(screenHeight - top * pixels, 1) - stripTop,
                    Round(area:GetWidth() * pixels, 1), Round(area:GetHeight() * pixels, 1),
                    Round((fontSize or 14) * frame:GetEffectiveScale() * screenHeight / 768, 0.1),
                    asked and covered)
            end
        end
    end
    return "L\t" .. table.concat(records, RECORD)
end

-- Mouse wheel steps over each chat window, counted since login: up adds,
-- down subtracts. The overlay cannot receive the wheel itself (clicks and
-- scrolling pass through it to the game), so with the overlay on a chat tab
-- the game window underneath gets the wheel and the count is sent as
-- "S\t<name>\t<count>" for the overlay to scroll by the difference. A count,
-- not single steps, so a newer one can replace one still waiting. Every count
-- is also sent now and then unchanged, so a companion started later knows where
-- counting stands before the first step. Counts start far apart from one login
-- to the next, so that a new start cannot be taken for scrolling.
local wheel = {}
local START = time() % 100000 * 1000

local function SayWheel(index, delta)
    local name = FCF_GetChatWindowInfo(index)
    if type(name) ~= "string" or name == "" then return end
    name = name:gsub("[%z\1-\31]", "")
    wheel[index] = (wheel[index] or START) + delta
    local key = "S\t" .. name .. "\t"
    ns.SendToStrip(key .. wheel[index], key)
end

function ns.WheelMoved(index, delta)
    if type(delta) == "number" then SayWheel(index, delta) end
end

local function WatchWheel()
    local hooked = 0
    for i = 1, NUM_CHAT_WINDOWS or 10 do
        local frame = _G["ChatFrame" .. i]
        if frame and frame.HookScript then
            frame:HookScript("OnMouseWheel", function(_, delta) ns.WheelMoved(i, delta) end)
            hooked = hooked + 1
        end
    end
    local on = not GetCVarBool or GetCVarBool("chatMouseScroll")
    ns.wheelSource = hooked .. " chat windows hooked" .. (on and "" or ", but mouse wheel scrolling is off in the game's chat options")
end

function ns.InitLayout()
    if not (C_Timer and C_Timer.NewTicker and FCF_GetChatWindowInfo) then
        ns.layoutSource = "none (no chat window API)"
        return
    end
    ns.layoutSource = "FCF_GetChatWindowInfo"
    ns.coverSource = (GetUIPanel and "GetUIPanel" or (WorldMapFrame and "the map only" or "none"))
        .. ", store: " .. ((StoreFrame_IsShown or CatalogShopInboundInterface) and "asked" or "cannot be asked")
    local ok, problem = pcall(WatchWheel)
    if not ok then ns.wheelSource = "failed: " .. tostring(problem) end
    local last, sentAt = nil, 0
    local ticker
    ticker = C_Timer.NewTicker(CHECK_TIME, function()
        local ok, text = pcall(Describe)
        if not ok then
            ns.layoutSource = "failed: " .. tostring(text)
            ns.Print("Could not read the chat windows, so the overlay cannot follow them: " .. tostring(text))
            ticker:Cancel()
            return
        end
        local now = GetTime()
        if text ~= last or now - sentAt >= RESEND_TIME then
            if now - sentAt >= RESEND_TIME then
                for i = 1, NUM_CHAT_WINDOWS or 10 do SayWheel(i, 0) end
            end
            last, sentAt = text, now
            ns.SendToStrip(text, "L\t")
        end
    end)
end
