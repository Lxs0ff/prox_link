local socket = require('shared/socket')
local ffi = require('ffi')

local TARGET_IP = '127.0.0.1'
local TARGET_PORT = 58420
local SEND_RATE_HZ = 60

local udp = socket.udp()
udp:settimeout(0)
udp:setpeername(TARGET_IP, TARGET_PORT)
local sim = ac.getSim()
local timer = 0
local interval = 1 / SEND_RATE_HZ
local packetsSent = 0
local sectime = 0
local lastError = nil

local function buildRoomString()
  local mapId = ac.getTrackFullID() or ac.getTrackID() or 'unknown'
  if sim.isOnlineRace then
    local ip = (ac.getServerIP and ac.getServerIP()) or '0.0.0.0'
    local port = (ac.getServerHttpPort and ac.getServerHttpPort()) or 0
    return string.format('%s:%s:%d', mapId, ip, port)
  else
    return string.format('%s:offline:0', mapId)
  end
end

ffi.cdef[[
  #pragma pack(push, 1)
  typedef struct {
    char room[128];
    float x;      
    float y;  
    float z;  
    float yaw;
    float pitch;
  } ProxLinkTelem;
  #pragma pack(pop)
]]

local PACKET_SIZE = ffi.sizeof('ProxLinkTelem')
local packet = ffi.new('ProxLinkTelem')
local roomStr = buildRoomString()
ffi.fill(packet.room, 128, 0)
ffi.copy(packet.room, roomStr, math.min(#roomStr, 127))

function script.update(dt)

  timer = timer + dt
  sectime = sectime + dt
  if timer < interval then return end
  timer = timer % interval

  if sectime >= 1 then
    sectime = 0
    packetsSent = 0
  end

  packet.x = sim.cameraPosition.x
  packet.y = sim.cameraPosition.y
  packet.z = sim.cameraPosition.z
  packet.yaw = math.atan2(sim.cameraLook.x, sim.cameraLook.z)
  packet.pitch = math.asin(math.max(-1.0, math.min(1.0, sim.cameraLook.y)))

  local ok, err = udp:send(ffi.string(packet, PACKET_SIZE))
  if ok then
    packetsSent = packetsSent + 1
  elseif err then
    lastError = tostring(err)
  end

end

function script.windowMain(dt)
  ui.text('Target: ' .. TARGET_IP .. ':' .. TARGET_PORT)
  ui.text('Rate: ' .. SEND_RATE_HZ .. ' Hz')
  ui.text('Packets Sent /s: ' .. (packetsSent/1))
  if lastError then
    ui.textColored('Status: Error (' .. lastError .. ')', rgbm(1, 0.3, 0.3, 1))
  else
    ui.textColored('Status: Active', rgbm(0.3, 1, 0.3, 1))
  end
end