local M = {}

local socketOk, socket = pcall(require, "socket")
local ffi = require("ffi")
local udp = nil

if not pcall(ffi.sizeof, "ProxLinkTelem") then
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
end

local PACKET_SIZE = ffi.sizeof("ProxLinkTelem")
local packet = ffi.new("ProxLinkTelem")

local TARGET_IP = "127.0.0.1"
local TARGET_PORT = 58420

local SEND_INTERVAL = 0.05
local ROOM_CHECK_INTERVAL = 1.0
local ERROR_LOG_INTERVAL = 5.0

local sendAccumulator = 0
local roomAccumulator = ROOM_CHECK_INTERVAL
local lastMissionFile = nil
local errorAccumulator = ERROR_LOG_INTERVAL

local MIN_HORIZONTAL_SQ = 4e-4

local function setRoom(name)
  ffi.fill(packet.room, 128, 0)
  ffi.copy(packet.room, name, math.min(#name, 127))
end

local function onExtensionLoaded()
  setRoom("None")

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
  local ok, cerr = udp:setpeername(TARGET_IP, TARGET_PORT)
  if not ok then
    log("W", "ProxLink", "setpeername failed (" .. tostring(cerr) .. "), falling back to sendto")
    M._useSendto = true
  end
  log("I", "ProxLink", "UDP socket ready; sending to " .. TARGET_IP .. ":" .. TARGET_PORT)
end

local function onExtensionUnloaded()
  if udp then
    udp:close()
    udp = nil
  end
end

local function getCameraAngles()
  if not (core_camera and core_camera.getQuat) then return 0, 0 end
  local q = core_camera.getQuat()
  if not q then return 0, 0 end

  local fwd = q * vec3(0, 1, 0)
  local horizontalSq = fwd.x * fwd.x + fwd.y * fwd.y
  local pitch = math.atan2(fwd.z, math.sqrt(horizontalSq))

  local yaw
  if horizontalSq > MIN_HORIZONTAL_SQ then
    yaw = math.atan2(fwd.x, fwd.y)
  else
    local up = q * vec3(0, 0, 1)
    if fwd.z < 0 then
      yaw = math.atan2(up.x, up.y)
    else
      yaw = math.atan2(-up.x, -up.y)
    end
  end
  return yaw, pitch
end

local function onPreRender(dtReal, dtSim, dtRaw)
  local delta = dtReal or dtRaw or 0
  if delta <= 0 then return end

  sendAccumulator = sendAccumulator + delta
  roomAccumulator = roomAccumulator + delta
  errorAccumulator = errorAccumulator + delta

  if sendAccumulator < SEND_INTERVAL then return end
  sendAccumulator = sendAccumulator - SEND_INTERVAL
  if sendAccumulator > SEND_INTERVAL then sendAccumulator = 0 end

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

  local yawRad, pitchRad = getCameraAngles()

  if getMissionFilename and roomAccumulator >= ROOM_CHECK_INTERVAL then
    roomAccumulator = 0
    local missionFile = getMissionFilename()
    if type(missionFile) == "string" and missionFile ~= "" then
      if missionFile ~= lastMissionFile then
        lastMissionFile = missionFile
        setRoom(missionFile:match("^/?levels/([^/]+)/") or missionFile)
      end
    elseif lastMissionFile ~= nil then
      lastMissionFile = nil
      setRoom("None")
    end
  end

  packet.x = playerX
  packet.y = playerZ
  packet.z = playerY
  packet.yaw = yawRad
  packet.pitch = pitchRad

  local data = ffi.string(packet, PACKET_SIZE)
  local sent, sendErr
  if M._useSendto then
    sent, sendErr = udp:sendto(data, TARGET_IP, TARGET_PORT)
  else
    sent, sendErr = udp:send(data)
  end
  if not sent and errorAccumulator >= ERROR_LOG_INTERVAL then
    errorAccumulator = 0
    log("E", "ProxLink", "UDP send failed: " .. tostring(sendErr))
  end
end

M.onExtensionLoaded = onExtensionLoaded
M.onExtensionUnloaded = onExtensionUnloaded
M.onPreRender = onPreRender

return M