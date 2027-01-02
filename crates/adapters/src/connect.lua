-- Eviction could drop the index or a position and make search answer as if nobody were there.
if redis.call('INFO','memory'):match('maxmemory_policy:([%w-]+)') ~= 'noeviction' then
    redis.call('HDEL',KEYS[1],'alive') -- keys may already be gone: stop answering, then warm up
    return 2
end
-- A restored snapshot belongs to a different Redis process.
local run = redis.call('INFO','server'):match('run_id:(%x+)')
if not run then return redis.error_reply('unknown Redis process') end
if redis.call('HGET',KEYS[1],'run') ~= run or redis.call('HEXISTS',KEYS[1],'warm') == 0 then
    local t = redis.call('TIME')
    -- The index starts empty, so a search cannot tell "nobody" from "not reported yet" until every
    -- provider on duty has had one availability window to report.
    local warm = t[1]*1000000 + t[2] + math.min(tonumber(ARGV[1]),60)*1000000
    local start = t[1]..string.format('%06d',t[2])
    redis.call('HSET',KEYS[1],'run',run,'start',start,'alive',start,
               'warm',string.format('%.0f',warm),'ttl',ARGV[1])
    redis.call('DEL',KEYS[2])
end
return redis.call('HGET',KEYS[1],'ttl') == ARGV[1] and 1 or 0
