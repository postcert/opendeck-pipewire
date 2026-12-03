//! Output App Volume action: controls the volume (and, on dial press, mute) of every
//! audio stream belonging to one or more chosen applications.
//!
//! The key/encoder shows the label and a live level bar aggregated across the
//! apps' streams (mean volume; muted only when every stream is).

use openaction::*;
use serde::{Deserialize, Serialize};

use crate::color::BarColors;
use crate::command::Command;
use crate::pw::{AppDesc, PwHandle};
use crate::refresh::Refresher;
use crate::ui::VolumeUi;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct AppVolumeSettings {
	/// `application.name` to control (e.g. "Firefox", "spotify"). Superseded by
	/// `apps`; still read for instances saved before groups existed.
	pub app: Option<String>,
	/// `application.name`s controlled together as one group (e.g. a "Music" dial
	/// for Firefox, YouTube Music and Plexamp).
	pub apps: Vec<String>,
	/// Custom label shown on the key.
	pub name: String,
	/// Step per key press / dial tick, in percent (clamped to 1–20).
	pub step: u8,
	/// What a Keypad press does: volume up, down, or toggle mute.
	pub mode: super::KeyMode,
	/// User-configurable level-bar colours (unmuted / muted).
	#[serde(flatten)]
	pub colors: BarColors,
	/// Custom icon and 100%-limit.
	#[serde(flatten)]
	pub ui: VolumeUi,
}

impl Default for AppVolumeSettings {
	fn default() -> Self {
		Self {
			app: None,
			apps: Vec::new(),
			name: String::new(),
			step: 5,
			mode: super::KeyMode::Up,
			colors: BarColors::default(),
			ui: VolumeUi::default(),
		}
	}
}

#[derive(Serialize)]
struct AppsMessage {
	event: &'static str,
	apps: Vec<AppDesc>,
}

impl AppVolumeSettings {
	/// The applications this instance controls: `apps`, or the single legacy `app`.
	pub fn targets(&self) -> Vec<String> {
		let apps: Vec<String> = self
			.apps
			.iter()
			.filter(|a| !a.is_empty())
			.cloned()
			.collect();
		if !apps.is_empty() {
			return apps;
		}
		self.app.iter().filter(|a| !a.is_empty()).cloned().collect()
	}
}

/// The key label: the custom name if set, else the application names, else "App".
pub fn label(settings: &AppVolumeSettings) -> String {
	if !settings.name.is_empty() {
		return settings.name.clone();
	}
	let targets = settings.targets();
	if targets.is_empty() {
		"App".to_owned()
	} else {
		targets.join(", ")
	}
}

pub struct AppVolumeAction {
	pub pw: PwHandle,
	pub refresher: Refresher,
}

#[async_trait]
impl Action for AppVolumeAction {
	const UUID: &'static str = super::action_uuid!("appvolume");
	type Settings = AppVolumeSettings;

	async fn key_down(
		&self,
		instance: &Instance,
		settings: &Self::Settings,
	) -> OpenActionResult<()> {
		let _event = crate::trace::Event::start(instance, "key_down");
		let step = super::step_fraction(settings.step);
		match settings.mode {
			super::KeyMode::Up => self.adjust(instance, settings, step).await,
			super::KeyMode::Down => self.adjust(instance, settings, -step).await,
			super::KeyMode::Mute => self.toggle_mute(instance, settings).await,
		}
	}

	async fn dial_rotate(
		&self,
		instance: &Instance,
		settings: &Self::Settings,
		ticks: i16,
		_pressed: bool,
	) -> OpenActionResult<()> {
		let _event = crate::trace::Event::start(instance, "dial_rotate");
		let step = super::step_fraction(settings.step);
		self.adjust(instance, settings, ticks as f32 * step).await
	}

	async fn dial_down(
		&self,
		instance: &Instance,
		settings: &Self::Settings,
	) -> OpenActionResult<()> {
		let _event = crate::trace::Event::start(instance, "dial_down");
		self.toggle_mute(instance, settings).await
	}

	async fn touch_tap(
		&self,
		instance: &Instance,
		settings: &Self::Settings,
		_position: (u16, u16),
		_hold: bool,
	) -> OpenActionResult<()> {
		let _event = crate::trace::Event::start(instance, "touch_tap");
		self.toggle_mute(instance, settings).await
	}

	async fn will_appear(
		&self,
		instance: &Instance,
		settings: &Self::Settings,
	) -> OpenActionResult<()> {
		self.refresher.set_app(&instance.instance_id, settings);
		crate::display::encoder_layout(instance).await?;
		let live = self.state(settings);
		let (vol, mute) = live.unwrap_or((0.0, false));
		self.render(instance, settings, live.is_some(), vol, mute)
			.await
	}

	async fn will_disappear(
		&self,
		instance: &Instance,
		_settings: &Self::Settings,
	) -> OpenActionResult<()> {
		self.refresher.forget_app(&instance.instance_id);
		crate::display::forget_preview(&instance.instance_id);
		Ok(())
	}

	async fn did_receive_settings(
		&self,
		instance: &Instance,
		settings: &Self::Settings,
	) -> OpenActionResult<()> {
		self.refresher.set_app(&instance.instance_id, settings);
		let live = self.state(settings);
		let (vol, mute) = live.unwrap_or((0.0, false));
		self.render(instance, settings, live.is_some(), vol, mute)
			.await
	}

	async fn property_inspector_did_appear(
		&self,
		instance: &Instance,
		_settings: &Self::Settings,
	) -> OpenActionResult<()> {
		instance
			.send_to_property_inspector(AppsMessage {
				event: "apps",
				apps: self.pw.apps(),
			})
			.await
	}
}

impl AppVolumeAction {
	/// The chosen apps, or `None` when none is configured.
	fn apps(&self, settings: &AppVolumeSettings) -> Option<Vec<String>> {
		Some(settings.targets()).filter(|apps| !apps.is_empty())
	}

	/// Live aggregate (volume_cubic, mute) of the chosen apps' streams, or `None`
	/// when no app is configured or none of them is currently playing.
	fn state(&self, settings: &AppVolumeSettings) -> Option<(f32, bool)> {
		self.apps(settings).and_then(|a| self.pw.app_state(&a))
	}

	async fn adjust(
		&self,
		instance: &Instance,
		settings: &AppVolumeSettings,
		delta_cubic: f32,
	) -> OpenActionResult<()> {
		let Some(apps) = self.apps(settings) else {
			return Ok(());
		};
		let live = self.pw.app_state(&apps);
		let (cur, mute) = live.unwrap_or((0.0, false));
		// Adjusting the volume of a muted app unmutes it.
		if mute {
			self.pw.send(Command::SetAppMute(apps.clone(), Some(false)));
		}
		let delta = settings.ui.limit_delta(cur, delta_cubic);
		self.pw.send(Command::AdjustAppVolume(apps, delta));
		// Optimistic render so the bar moves instantly (the real Props event will
		// reconcile a moment later).
		let next = (cur + delta).clamp(0.0, settings.ui.max_cubic());
		self.render(instance, settings, live.is_some(), next, false)
			.await
	}

	async fn toggle_mute(
		&self,
		instance: &Instance,
		settings: &AppVolumeSettings,
	) -> OpenActionResult<()> {
		let Some(apps) = self.apps(settings) else {
			return Ok(());
		};
		let live = self.pw.app_state(&apps);
		self.pw.send(Command::SetAppMute(apps, None));
		// The command is applied asynchronously, so render the flipped state
		// optimistically (the Props event will reconcile a moment later).
		let (vol, mute) = live.unwrap_or((0.0, false));
		self.render(instance, settings, live.is_some(), vol, !mute)
			.await
	}

	async fn render(
		&self,
		instance: &Instance,
		settings: &AppVolumeSettings,
		known: bool,
		vol: f32,
		mute: bool,
	) -> OpenActionResult<()> {
		let text = label(settings);
		crate::display::app(
			instance,
			crate::display::Label::from_field(&settings.name, &text),
			known,
			vol,
			mute,
			&settings.colors,
			&settings.ui,
		)
		.await
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn label_prefers_custom_name() {
		let custom = AppVolumeSettings {
			app: Some("Brave".to_owned()),
			name: "Browser".to_owned(),
			..AppVolumeSettings::default()
		};
		assert_eq!(label(&custom), "Browser");
		let plain = AppVolumeSettings {
			app: Some("Brave".to_owned()),
			..AppVolumeSettings::default()
		};
		assert_eq!(label(&plain), "Brave");
		assert_eq!(label(&AppVolumeSettings::default()), "App");
	}

	#[test]
	fn targets_prefer_group_over_legacy_app() {
		let group = AppVolumeSettings {
			app: Some("Firefox".to_owned()),
			apps: vec!["Firefox".to_owned(), "".to_owned(), "Plexamp".to_owned()],
			..AppVolumeSettings::default()
		};
		assert_eq!(group.targets(), ["Firefox", "Plexamp"]);
		assert_eq!(label(&group), "Firefox, Plexamp");
		let legacy = AppVolumeSettings {
			app: Some("Firefox".to_owned()),
			..AppVolumeSettings::default()
		};
		assert_eq!(legacy.targets(), ["Firefox"]);
	}
}
