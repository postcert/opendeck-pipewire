//! Bluetooth headsets, whose microphone only exists in their headset profile.
//!
//! A headset in a high-quality (A2DP) profile has no input at all. Unless
//! WirePlumber keeps a standing microphone for it (its
//! `bluetooth.autoswitch-to-headset-profile` setting), picking that microphone as
//! the default input names a node that does not exist, and the choice is ignored.
//! Switching the headset to a profile with an input makes the microphone appear,
//! under the same name, and WirePlumber then applies the configured default.

use std::collections::HashMap;

/// A device profile as listed in its `EnumProfile` params.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ProfileInfo {
	pub priority: i32,
	pub available: bool,
}

/// The Bluetooth address a microphone's `node.name` carries, colon-separated and
/// upper-case: `bluez_input.6C:B1:33:68:71:71` (WirePlumber's standing
/// microphone) and `bluez_input.6C_B1_33_68_71_71.0` (the raw headset input) both
/// give `6C:B1:33:68:71:71`.
pub(super) fn source_address(node_name: &str) -> Option<String> {
	let rest = node_name.strip_prefix("bluez_input.")?;
	let address = rest.get(..17)?.replace('_', ":").to_ascii_uppercase();
	let well_formed = address.split(':').count() == 6
		&& address
			.split(':')
			.all(|byte| byte.len() == 2 && byte.chars().all(|c| c.is_ascii_hexdigit()));
	let ends_there = matches!(rest[17..].chars().next(), None | Some('.'));
	(well_formed && ends_there).then_some(address)
}

/// The profile to switch a headset to so its microphone appears: the available
/// one with the highest priority among those an input route works in. `None`
/// when the device has no input at all.
pub(super) fn headset_profile(
	profiles: &HashMap<i32, ProfileInfo>,
	input_routes: &HashMap<i32, Vec<i32>>,
) -> Option<i32> {
	input_routes
		.values()
		.flatten()
		.filter_map(|index| profiles.get(index).map(|p| (*index, *p)))
		.filter(|(_, p)| p.available)
		.max_by_key(|(index, p)| (p.priority, *index))
		.map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn address_from_either_microphone_name() {
		let expected = Some("6C:B1:33:68:71:71".to_owned());
		assert_eq!(source_address("bluez_input.6C:B1:33:68:71:71"), expected);
		assert_eq!(source_address("bluez_input.6C_B1_33_68_71_71.0"), expected);
		assert_eq!(source_address("bluez_input.6c_b1_33_68_71_71.0"), expected);
	}

	#[test]
	fn other_names_have_no_address() {
		assert_eq!(source_address("bluez_output.6C_B1_33_68_71_71.1"), None);
		assert_eq!(source_address("alsa_input.usb-Astro_A50.mono-chat"), None);
		assert_eq!(source_address("bluez_input.6C_B1_33"), None);
		assert_eq!(source_address("bluez_input.6C_B1_33_68_71_71x"), None);
		assert_eq!(source_address("bluez_input.GG_B1_33_68_71_71.0"), None);
	}

	/// The profiles and routes a pair of earbuds reports (as `pw-dump` shows
	/// them): two A2DP profiles, output only, and two headset profiles that also
	/// carry the microphone.
	fn earbuds() -> (HashMap<i32, ProfileInfo>, HashMap<i32, Vec<i32>>) {
		let profile = |priority| ProfileInfo {
			priority,
			available: true,
		};
		let profiles = HashMap::from([
			(0, profile(0)),
			(131073, profile(132)),
			(131074, profile(131)),
			(196864, profile(4)),
			(196865, profile(5)),
		]);
		let input_routes = HashMap::from([(0, vec![196864, 196865])]);
		(profiles, input_routes)
	}

	#[test]
	fn picks_the_best_profile_with_a_microphone() {
		let (profiles, input_routes) = earbuds();
		assert_eq!(headset_profile(&profiles, &input_routes), Some(196865));
	}

	#[test]
	fn skips_unavailable_profiles() {
		let (mut profiles, input_routes) = earbuds();
		profiles.get_mut(&196865).unwrap().available = false;
		assert_eq!(headset_profile(&profiles, &input_routes), Some(196864));
	}

	#[test]
	fn no_input_route_no_profile() {
		let (profiles, _) = earbuds();
		assert_eq!(headset_profile(&profiles, &HashMap::new()), None);
	}
}
