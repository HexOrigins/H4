local t = redis.call('TIME')
local ids = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf',t[1]*1000+math.floor(t[2]/1000),'LIMIT',0,ARGV[1])
for _,id in ipairs(ids) do
    redis.call('ZREM',KEYS[1],id)
end
return #ids
