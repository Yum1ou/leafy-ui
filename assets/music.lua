-- Runs inside Leafy Music's mpv. Lets songs overlap (a second mpv plays the
-- end of the last one: `music-tail.lua`), and remembers the song, how far it was, the
-- queue, shuffle and repeat, for the next time (also after logging out).
local o = { state = "", list = "", at = 0, shuffle = false, fade = 0, tail = "", flag = "", app = "" }
require("mp.options").read_options(o, "leafy")

local at, length, path, pos = 0, 0, nil, 0
local first, written = true, nil

local function put(file, text)
    local f = io.open(file .. ".part", "w")
    if not f then return end
    f:write(text)
    f:close()
    os.rename(file .. ".part", file)
end

local function save()
    if o.state == "" or not path then return end
    local songs = {}
    for _, i in ipairs(mp.get_property_native("playlist") or {}) do
        songs[#songs + 1] = i.filename
    end
    local all = "#EXTM3U\n" .. table.concat(songs, "\n") .. "\n"
    -- The queue is long and seldom another one.
    if #songs > 0 and all ~= written then
        put(o.list, all)
        written = all
    end
    local one = mp.get_property("loop-file") ~= "no"
    local round = mp.get_property("loop-playlist") ~= "no"
    put(o.state, string.format("at %.1f\nlength %.1f\npos %d\nshuffle %s\nrepeat %s\npath %s\n",
        at, length, pos, tostring(mp.get_property_bool("shuffle", false)), one and "one" or round and "all" or "off", path))
end

local function look()
    at = mp.get_property_number("time-pos", at)
end

mp.add_hook("on_load", 50, function()
    if first and o.at > 0 then
        mp.set_property("file-local-options/start", tostring(o.at))
    end
end)

mp.register_event("file-loaded", function()
    path = mp.get_property("path")
    pos = mp.get_property_number("playlist-pos", 0)
    length = mp.get_property_number("duration", 0)
    at = first and o.at or 0
    if first and o.shuffle then
        mp.set_property_bool("shuffle", true)
    end
    first = false
    save()
end)

-- When it quits the place in the song is no longer known: looked at now and
-- then (nothing is written).
local seen, still, lost
-- Playing straight to a card that was unplugged mpv stands still for good:
-- it waits, and goes on when the card is back.
local function card()
    local id = (mp.get_property("audio-device") or ""):match("^alsa/hw:CARD=([^,]+)")
    if o.app == "" or not id or lost or mp.get_property("current-ao") ~= "alsa" then return end
    local now = mp.get_property_number("time-pos")
    still = (now and now == seen and not mp.get_property_bool("seeking")) and (still or 0) + 1 or 0
    seen = now
    local function there()
        local f = io.open("/proc/asound/" .. id .. "/pcm0p/info")
        if f then f:close() end
        return f ~= nil
    end
    if there() and still < 2 then return end
    lost, still = true, 0
    mp.set_property_bool("pause", true)
    local tries, wait = 0, nil
    wait = mp.add_periodic_timer(2, function()
        tries = tries + 1
        -- Played some other way meanwhile, or never came back.
        if tries > 300 or not mp.get_property_bool("pause") then
            wait:kill()
            lost = false
        elseif there() then
            wait:kill()
            mp.command_native_async({ name = "subprocess", playback_only = false, args = { o.app, "music", "again" } }, function()
                lost = false
                mp.set_property_bool("pause", false)
            end)
        end
    end)
end
local clock = mp.add_periodic_timer(2, function()
    look()
    card()
end)
mp.observe_property("pause", "bool", function(_, on)
    if on then clock:stop() else clock:resume() end
end)
for _, name in ipairs({ "pause", "shuffle", "loop-file", "loop-playlist" }) do
    mp.observe_property(name, "native", function()
        if path then
            look()
            save()
        end
    end)
end
mp.register_event("shutdown", save)

-- Songs that overlap. Straight to a card (alsa) only one can play, and there
-- every bit is to stay as it is: no overlap.
local timer, armed, coming

local function drop()
    if timer then timer:kill() end
    if armed then os.remove(o.flag) end
    timer, armed = nil, false
end

local function flag(text)
    local f = io.open(o.flag, "w")
    if f then
        f:write(text)
        f:close()
    end
end

local function over()
    timer = nil
    local count, now = mp.get_property_number("playlist-count", 0), mp.get_property_number("playlist-pos", -1)
    local more = now + 1 < count or (count > 1 and mp.get_property("loop-playlist") ~= "no")
    if not more or mp.get_property("loop-file") ~= "no" or mp.get_property("current-ao") == "alsa" or mp.get_property_bool("pause") then return end
    local len = mp.get_property_number("duration", 0)
    if len < o.fade * 3 or o.tail == "" then return end
    -- The second one opens the file and waits for the word.
    flag("wait")
    armed = true
    mp.command_native_async({
        name = "subprocess", playback_only = false, capture_stdout = false,
        args = { "mpv", "--no-config", "--load-scripts=no", "--no-video", "--no-terminal", "--pause", "--start=" .. (len - o.fade),
            "--volume=" .. mp.get_property_number("volume", 100), "--mute=" .. mp.get_property("mute", "no"),
            "--ao=" .. mp.get_property("current-ao", ""),
            "--af=lavfi=[afade=t=out:st=" .. (len - o.fade) .. ":d=" .. o.fade .. ":curve=qsin]",
            "--script=" .. o.tail, "--script-opts-append=tail-flag=" .. o.flag, "--", mp.get_property("path") },
    }, function() end)
    local left = mp.get_property_number("time-remaining", 0) - o.fade
    timer = mp.add_timeout(math.max(left, 0.05), function()
        timer = nil
        flag("go")
        -- (It hears that within a few hundredths of a second.)
        timer = mp.add_timeout(0.04, function()
            timer = nil
            armed = false
            coming = true
            mp.commandv("playlist-next", "weak")
        end)
    end)
end

local function plan()
    drop()
    if o.fade <= 0 or mp.get_property_bool("pause") then return end
    local left = mp.get_property_number("time-remaining")
    -- A second and a half to get ready.
    if left and left > o.fade + 1.5 then timer = mp.add_timeout(left - o.fade - 1.5, over) end
end

mp.add_hook("on_load", 40, function()
    if coming then
        mp.set_property("file-local-options/af", "lavfi=[afade=t=in:st=0:d=" .. o.fade .. ":curve=qsin]")
    end
end)
mp.register_event("file-loaded", function()
    -- Another song was chosen: the old one does not go on under it.
    if not coming then flag("stop") os.remove(o.flag) end
    coming = false
    plan()
end)
mp.register_event("playback-restart", plan)
mp.observe_property("pause", "bool", function(_, on)
    if on then drop() os.remove(o.flag) else plan() end
end)
mp.register_event("shutdown", function() os.remove(o.flag) end)
mp.register_script_message("leafy-fade", function(n)
    o.fade = tonumber(n) or 0
    plan()
end)
