-- Remove a position now and leave an ordering watermark that rejects observations taken before this
-- moment. A stalled write whose client clock ran ahead can still land; it then expires like any other.
local t = redis.call('TIME')
local now = t[1]*1000000 + t[2]
redis.call('ZREM',KEYS[2],ARGV[1])
redis.call('DEL',KEYS[1])
redis.call('HSET',KEYS[1],'obs',string.format('%.0f',now))
redis.call('PEXPIREAT',KEYS[1],math.ceil(now/1000) + tonumber(ARGV[2])*1000)
return 1
