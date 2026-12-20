-- Optional upstream check. Run from this directory with trusted, verified sources.
-- Extract only the functions under test. No plugin initialization or network.
local env = {
    io = io, pcall = pcall, lshift = bit.lshift,
    md5 = dofile("target/upstream/sha2.lua").md5,
    util = {}, KOSync = {}, ProgressSync = {},
    CHECKSUM_METHOD = { BINARY = 0, FILENAME = 1 },
    BookOrbitStateManager = { repairFileIdentity = function() end },
    logger = { dbg = function() end },
    Event = { new = function(_, name, value) return { name, value } end },
}

local function extract(file, names)
    local source = assert(io.open("target/upstream/" .. file, "rb"))
    local code = source:read("*a")
    source:close()
    for _, name in ipairs(names) do
        local pattern = "function " .. name:gsub("%.", "%%.") .. "%(.-\nend"
        local chunk = assert(loadstring(assert(code:match(pattern), name)))
        setfenv(chunk, env)
        chunk()
    end
end

extract("util.lua", { "util.partialMD5" })
extract("kosync.lua", { "KOSync:getDocumentDigest", "KOSync:getFileDigest",
                        "KOSync:getLastProgress", "KOSync:syncToProgress" })
extract("bookorbit_progress_sync.lua", { "ProgressSync:getDocumentDigest",
    "ProgressSync:getLastProgress", "ProgressSync:syncToProgress" })

local settings = {}
function settings:readSetting(key) return self[key] end
function settings:saveSetting(key, value) self[key] = value end
local ui = { document = { info = { has_pages = false } }, doc_settings = settings }
function ui:handleEvent(event) self.event = event end
local ko, orbit = env.KOSync, env.ProgressSync
ko.ui, orbit.ui = ui, ui
ko.settings = { checksum_method = env.CHECKSUM_METHOD.BINARY }

for line in io.lines("upstream.tsv") do
    local name, expected = line:match("^(.-%.epub)\t(%x+)\t")
    if name then
        ui.document.file = "target/books/" .. name
        local digest = assert(env.util.partialMD5(ui.document.file))
        assert(digest == expected, name)
        settings.partial_md5_checksum = "stale"
        assert(orbit:getDocumentDigest() == digest)
        assert(ko:getDocumentDigest() == digest)
        print(name, digest)
    end
end

local count = 0
for line in io.lines("synthetic.tsv") do
    local xp = line:match("^%d+\t%d+\t([^\t]+)")
    if xp then
        ui.rolling = { getLastProgress = function() return xp end }
        for _, plugin in ipairs({ ko, orbit }) do
            ui.event = nil
            assert(plugin:getLastProgress() == xp)
            plugin:syncToProgress(xp)
            assert(ui.event[1] == "GotoXPointer" and ui.event[2] == xp)
        end
        count = count + 1
    end
end
assert(count > 0)
print(count, "synthetic pointers forwarded by both plugins (mock UI)")
