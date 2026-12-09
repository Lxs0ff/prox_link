local M = {}

local socketOk, socket = pcall(require, "socket")
local ffi = require("ffi")
local udp = nil

ffi.cdef[[
  typedef struct {
    char room[128];
    float x;
    float y;
    float z;
    float yaw;
    float pitch;
  } ProxLinkTelem;
]]

local PACKET_SIZE = ffi.sizeof("ProxLinkTelem")
local packet = ffi.new("ProxLinkTelem")

local function onExtensionLoaded()
  if not socketOk then
    log("E", "ProxLink", "Cannot load LuaSocket: " .. tostring(socket))
    return
  end

  local createOk, sock, err = pcall(socket.udp)
  if not createOk then
    log("E", "ProxLink", "Could not create UDP socket: " .. tostring(sock))
    return
  end
  if not sock then
    log("E", "ProxLink", "Could not create UDP socket: " .. tostring(err))
    return
  end

  udp = sock
  udp:settimeout(0)
  log("I", "ProxLink", "UDP socket ready; sending to 127.0.0.1:58420")
end

local function onExtensionUnloaded()
  if udp then
    udp:close()
    udp = nil
  end
end

local function onUpdate(dtReal, dtSim, dtRaw)
  if not udp then return end

  local playerX, playerY, playerZ = 0, 0, 0
  local playerObj = be:getPlayerVehicle(0)

  if playerObj then
    local pos = playerObj:getPosition()
    playerX, playerY, playerZ = pos.x, pos.y, pos.z
  elseif core_camera and core_camera.getPosition then
    local camPos = core_camera.getPosition()
    playerX, playerY, playerZ = camPos.x, camPos.y, camPos.z
  end

  if not core_camera or not core_camera.getQuat then return end
  local camQuat = core_camera.getQuat()
  if not camQuat then return end

  local forward = camQuat * vec3(0, 1, 0)
  local yawRad = math.atan2(forward.x, forward.y)
  local horizontalLen = math.sqrt(forward.x * forward.x + forward.y * forward.y)
  local pitchRad = math.atan2(forward.z, horizontalLen)

  local levelId = "None"
  if getCurrentLevelIdentifier then
    levelId = tostring(getCurrentLevelIdentifier() or "None")
  end

  ffi.fill(packet.room, 128, 0)
  ffi.copy(packet.room, levelId, math.min(#levelId, 127))

  packet.x = playerX
  packet.y = playerY
  packet.z = playerZ
  packet.yaw = yawRad
  packet.pitch = pitchRad

  local data = ffi.string(packet, PACKET_SIZE)
  local sent, sendErr = udp:sendto(data, "127.0.0.1", 58420)
  if not sent then
    log("E", "ProxLink", "UDP send failed: " .. tostring(sendErr))
  end
end

M.onExtensionLoaded = onExtensionLoaded
M.onExtensionUnloaded = onExtensionUnloaded
M.onUpdate = onUpdate

return M