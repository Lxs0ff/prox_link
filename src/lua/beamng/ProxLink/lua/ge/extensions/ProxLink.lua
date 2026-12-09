local M = {}

local socket = require("socket")
local ffi = require('ffi')
local udp = nil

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

local function onExtensionLoaded()
  udp = socket.udp()
  udp:settimeout(0)
  local ok, err = udp:setsockname("*", 58420)
  if not ok then
    log('E', 'myCustomMod', 'Failed to bind UDP socket: ' .. tostring(err))
  else
    log('I', 'myCustomMod', 'UDP socket bound to port 58420')
  end
  log('I', 'ProxLink', 'Prox Link Game Engine Lua bridge loaded!')
end

local function onUpdate(dtReal, dtSim, dtRaw)
  if not udp then return end
  local playerX, playerY, playerZ = 0, 0, 0
  local playerObj = be:getPlayerVehicle(0)

  if playerObj then
    local pos = playerObj:getPosition()
    playerX, playerY, playerZ = pos.x, pos.y, pos.z
  elseif core_camera.getPosition then
    local camPos = core_camera.getPosition()
    playerX, playerY, playerZ = camPos.x, camPos.y, camPos.z
  end

  local camQuat = core_camera.getQuat()
  local forward = camQuat * vec3(0, 1, 0)

  local yawRad = math.atan2(forward.x, forward.y)
  local horizontalLen = math.sqrt(forward.x * forward.x + forward.y * forward.y)
  local pitchRad = math.atan2(forward.z, horizontalLen)

  if getCurrentLevelIdentifier then
    local levelId = getCurrentLevelIdentifier()
  else
    local levelId = "None"
  end

  ffi.fill(packet.room, 128, 0)
  ffi.copy(packet.room, levelId, math.min(#levelId, 127))
  
  packet.x = playerX
  packet.y = playerY
  packet.z = playerZ
  packet.yaw = yawRad
  packet.pitch = pitchRad
  udp:sendto(, "127.0.0.1", 58420)
end

M.onExtensionLoaded = onExtensionLoaded
M.onUpdate = onUpdate

return M