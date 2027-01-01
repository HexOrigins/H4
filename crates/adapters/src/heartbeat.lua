local t = redis.call('TIME')
local now = t[1]*1000000 + t[2]
local epoch = tonumber(redis.call('HGET',KEYS[1],'start'))
if not epoch then return -2 end
local obs, ttl = tonumber(ARGV[2]), tonumber(ARGV[7])
if obs < epoch or obs <= now - ttl*1000000 then return -1 end
if obs > now then return -3 end
if redis.call('HGET',KEYS[1],'ttl') ~= ARGV[7] then return -2 end
local prev = redis.call('HGET',KEYS[2],'obs')
if prev and tonumber(prev) >= epoch and tonumber(prev) >= obs then return 0 end
local expires = math.ceil(now/1000) + ttl*1000
-- A withdrawal retains only its ordering timestamp.
if ARGV[6] == "0" then
    redis.call("ZREM",KEYS[3],ARGV[1])
    redis.call("DEL",KEYS[2])
    redis.call("HSET",KEYS[2],"obs",ARGV[2])
    redis.call("PEXPIREAT",KEYS[2],expires)
    return 1
end
-- Compare and write in the same script so concurrent heartbeats cannot race.
if prev and tonumber(prev) >= epoch then
    local old = redis.call('HMGET',KEYS[2],'lat','lng','accuracy')
    if old[1] and old[2] and old[3] then
        local rad = math.pi / 180
        local lat1, lat2 = tonumber(old[1])*rad, tonumber(ARGV[3])*rad
        local dlat = lat2 - lat1
        local dlng = (tonumber(ARGV[4]) - tonumber(old[2]))*rad
        local a = math.sin(dlat/2)^2 + math.cos(lat1)*math.cos(lat2)*math.sin(dlng/2)^2
        local distance = 2*6371000*math.asin(math.sqrt(math.min(1, a)))
        local allowance = tonumber(old[3]) + tonumber(ARGV[5]) + 70*(obs-tonumber(prev))/1000000
        if distance > allowance then return -4 end
    end
end
local stale = redis.call("ZRANGEBYSCORE",KEYS[3],"-inf",math.floor(now/1000),"LIMIT",0,32)
for _,id in ipairs(stale) do redis.call("ZREM",KEYS[3],id) end
redis.call('ZADD',KEYS[3],expires,ARGV[1])
redis.call('EXPIRE',KEYS[3],ttl)
redis.call('HSET',KEYS[2],'obs',ARGV[2],'lat',ARGV[3],'lng',ARGV[4],
           'accuracy',ARGV[5],'capacity',ARGV[6])
redis.call('PEXPIREAT',KEYS[2],expires)
return 1
