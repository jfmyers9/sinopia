-- Optional cross-check using local upstream sources. Only use trusted copies.
local source = assert(io.open("target/upstream/util.lua", "rb"))
local fn = assert(source:read("*a"):match("function util%.partialMD5%(filepath%).-\nend"))
source:close()
local util = {}
local chunk = assert(loadstring(fn))
setfenv(chunk, {
    util = util, io = io, lshift = bit.lshift,
    md5 = dofile("target/upstream/sha2.lua").md5,
})
chunk()
for _, path in ipairs(arg) do
    print(assert(util.partialMD5(path)), path)
end
