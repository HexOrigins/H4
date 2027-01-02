-- Called only while updates can be accepted. A position is already up to one reporting interval old when
-- an outage starts, so a gap of half the availability window (30 s) can expire it without anyone leaving:
-- search then warms up again. That covers providers reporting at least that often. Replay protection is
-- unchanged.
local t = redis.call('TIME')
local now = t[1]*1000000 + t[2]
local window = math.min(tonumber(ARGV[1]),60)*1000000
local alive = tonumber(redis.call('HGET',KEYS[1],'alive'))
if not alive or now - alive > window/2 then
    redis.call('HSET',KEYS[1],'warm',string.format('%.0f',now + window))
end
redis.call('HSET',KEYS[1],'alive',string.format('%.0f',now))
return 1
