local epoch = redis.call('HGET',KEYS[1],'start')
if not epoch then return redis.error_reply('missing epoch') end
local t = redis.call('TIME')
local now = t[1]*1000+math.floor(t[2]/1000)
local rows = {}
local warm = tonumber(redis.call('HGET',KEYS[1],'warm'))
if not warm then return redis.error_reply('missing warm-up') end
local micros = t[1]*1000000 + t[2]
local alive = tonumber(redis.call('HGET',KEYS[1],'alive'))
local window = math.min(tonumber(ARGV[2]),60)*1000000
if micros < warm or not alive or micros - alive > window/2 then return {t,epoch,2,rows} end
local ids = redis.call('ZRANGEBYSCORE',KEYS[2],now+1,'+inf','LIMIT',0,2001)
if #ids > 2000 then return {t,epoch,1,rows} end
for _,id in ipairs(ids) do
    local key = ARGV[1]..id
    if redis.call('PTTL',key)>0 then
        local row = redis.pcall('HMGET',key,'obs','lat','lng','accuracy','capacity')
        table.insert(rows,{id,row[1] or '',row[2] or '',row[3] or '',row[4] or '',row[5] or ''})
    end
end
return {t,epoch,0,rows}
