-- Prints before it fails, so that the answer does not begin with the failure.
function update()
	if held("Fail") then
		print("started")
		error("broken")
	end
end
