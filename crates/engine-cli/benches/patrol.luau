-- Every enemy walks to and fro, and turns around once per second.
function update(dt, frame)
	local direction = if frame // 60 % 2 == 0 then 1 else -1
	for _, id in world.query("Enemy", "RigidBody") do
		local speed = world.get(id, "Enemy.speed") * direction
		world.set(id, "RigidBody.vel", vector.create(speed, 0, 0))
	end
end
