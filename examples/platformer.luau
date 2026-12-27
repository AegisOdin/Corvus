-- Touching the goal wins. Falling off the level sends the player back to the start.
local start

function update()
	for _, player in world.query("Player", "Transform") do
		local pos = world.get(player, "Transform.pos")
		start = start or pos
		if pos.y < -5 then
			signal("Fell", player)
			world.set(player, "Transform.pos", start)
			world.set(player, "RigidBody.vel", vector.zero)
		end
	end
end

function on_trigger(sensor, body)
	if world.has(sensor, "Goal") and world.has(body, "Player") then
		signal("Reached", "Goal")
	end
end
