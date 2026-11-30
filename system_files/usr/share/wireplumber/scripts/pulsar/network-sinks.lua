-- Pulsar: a speaker on the network is used only when someone picks it.
--
-- PipeWire marks every sink it reaches over the network (AirPlay, PulseAudio
-- tunnels, ROC, RTP, Snapcast) with node.network = true. WirePlumber ranks
-- them like local outputs, so on a machine with no local output the first
-- speaker discovered becomes the default and the fallback target, and every
-- desktop sound plays there. An AirPlay soundbar then drops the TV it was
-- playing for a notification blip, and does not switch back.
--
-- These hooks leave network sinks out of the automatic choices only:
--   * the default node, unless the user configured it or it is in the
--     user's stored history (those hooks run first and select it);
--   * the fallback target for a stream with nowhere else to go.
-- A stream that names its target, or follows a default the user chose,
-- still reaches the speaker.

cutils = require ("common-utils")
lutils = require ("linking-utils")
futils = require ("filter-utils")
log = Log.open_topic ("s-pulsar-network-sinks")

local function is_network (props)
  return props ~= nil and cutils.parseBool (props ["node.network"])
end

SimpleEventHook {
  name = "pulsar/default-nodes/skip-network-nodes",
  after = { "default-nodes/find-selected-default-node",
            "default-nodes/find-stored-default-node" },
  before = "default-nodes/find-best-default-node",
  interests = {
    EventInterest {
      Constraint { "event.type", "=", "select-default-node" },
    },
  },
  execute = function (event)
    local available = event:get_data ("available-nodes")
    available = available and available:parse ()
    if not available then
      return
    end

    -- Only find-best-default-node reads what is left. A node the user chose
    -- was selected by the hooks before this one, above the priority at which
    -- find-best-default-node keeps the selection without ranking anything.
    local kept = {}

    for _, props in ipairs (available) do
      if is_network (props) then
        log:info ("not choosing network node " .. tostring (props ["node.name"]) ..
            " as default on its own")
      else
        table.insert (kept, Json.Object (props))
      end
    end

    event:set_data ("available-nodes", Json.Array (kept))
  end
}:register ()

-- Marks a stream that reached the fallback search with no target yet.
SimpleEventHook {
  name = "pulsar/linking/mark-fallback-target",
  after = { "linking/find-defined-target",
            "linking/find-filter-target",
            "linking/find-media-role-target",
            "linking/find-media-role-sink-target",
            "linking/find-audio-group-target",
            "linking/find-default-target" },
  before = "linking/find-best-target",
  interests = {
    EventInterest {
      Constraint { "event.type", "=", "select-target" },
    },
  },
  execute = function (event)
    if event:get_data ("target") == nil then
      event:set_data ("pulsar.fallback-target", true)
    end
  end
}:register ()

SimpleEventHook {
  name = "pulsar/linking/skip-network-fallback-target",
  after = "linking/find-best-target",
  before = { "linking/get-filter-from-target", "linking/prepare-link" },
  interests = {
    EventInterest {
      Constraint { "event.type", "=", "select-target" },
    },
  },
  execute = function (event)
    local target = event:get_data ("target")
    if target == nil or not event:get_data ("pulsar.fallback-target") then
      return
    end

    local node = target:get_associated_proxy ("node")
    local props = node and node.properties or target.properties
    if not is_network (props) then
      return
    end
    log:info (event:get_subject (), "not sending to network node " ..
        tostring (props ["node.name"]) .. " as a fallback")

    -- The best local output instead, by find-best-target's own rules (one
    -- ranked below the speaker was passed over for it): none, and the
    -- stream waits for one, as before.
    local _, om, si, si_props, si_flags = lutils:unwrap_select_target_event (event)
    local direction = cutils.getTargetDirection (si_props)
    local picked, picked_pass, picked_prio, picked_plug = nil, false, 0, 0
    for t in om:iterate {
      type = "SiLinkable",
      Constraint { "item.node.type", "=", "device" },
      Constraint { "item.node.direction", "=", direction },
      Constraint { "media.type", "=", si_props ["media.type"] },
    } do
      local tp = t.properties
      local tn = t:get_associated_proxy ("node")
      local group = tn and tn.properties ["node.link-group"]
      if is_network (tn and tn.properties or tp) then
        goto skip
      end
      if group ~= nil and futils.is_filter_smart (direction, group) then
        goto skip
      end
      if not lutils.canLink (si_props, t) or not lutils.haveAvailableRoutes (tp) then
        goto skip
      end
      do
        local compatible, can_pass = lutils.checkPassthroughCompatibility (si, t)
        if not compatible then
          goto skip
        end
        local prio = tonumber (tp ["priority.session"]) or 0
        local plug = tonumber (tp ["item.plugged.usec"]) or 0
        if picked == nil or prio > picked_prio or (prio == picked_prio and plug > picked_plug) then
          picked, picked_pass, picked_prio, picked_plug = t, can_pass, prio, plug
        end
      end
      ::skip::
    end
    if picked then
      log:info (event:get_subject (), "... a local output instead: " ..
          tostring (picked.properties ["node.name"]))
      si_flags.can_passthrough = picked_pass
    end
    event:set_data ("target", picked)
  end
}:register ()

-- WirePlumber loads this script after its own default-nodes and linking
-- hooks, so a speaker PipeWire found before then may already have been
-- chosen without these hooks. Choose again now that they are in place.
local source = Plugin.find ("standard-event-source")
if source then
  source:call ("schedule-rescan", "default-nodes")
  source:call ("schedule-rescan", "linking")
end
