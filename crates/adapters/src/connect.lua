-- A restored snapshot belongs to a different Redis process.
local run = redis.call('INFO','server'):match('run_id:(%x+)')
if not run then return redis.error_reply('unknown Redis process') end
if redis.call('HGET',KEYS[1],'run') ~= run then
    local t = redis.call('TIME')
    redis.call('HSET',KEYS[1],'run',run,'start',t[1]..string.format('%06d',t[2]),'ttl',ARGV[1])
    redis.call('DEL',KEYS[2])
end
return redis.call('HGET',KEYS[1],'ttl') == ARGV[1] and 1 or 0
