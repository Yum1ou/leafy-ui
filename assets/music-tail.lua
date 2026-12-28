-- The end of a song under the next one (`music.lua`): plays when the flag
-- says "go", and stops when the flag is gone.
local o = { flag = "" }
require("mp.options").read_options(o, "tail")

local gone = false
mp.set_property("keep-open", "no")
mp.add_periodic_timer(0.01, function()
    if gone then return end
    local f = io.open(o.flag, "r")
    local word = f and f:read("*a")
    if f then f:close() end
    if word == "go" then
        mp.set_property_bool("pause", false)
    elseif word ~= "wait" and word ~= "" then
        gone = true
        mp.command("quit")
    end
end)
-- Nobody came.
mp.add_timeout(20, function() mp.command("quit") end)
