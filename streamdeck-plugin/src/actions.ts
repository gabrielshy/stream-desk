import {
	action,
	SingletonAction,
	type DidReceiveSettingsEvent,
	type KeyAction,
	type KeyDownEvent,
	type WillAppearEvent,
	type WillDisappearEvent,
} from "@elgato/streamdeck";

import type { Controller, KeyHandle } from "./controller.js";
import { breakSpec, sceneSpec, type KeySpec } from "./keys.js";
import { toDataUrl } from "./render.js";

/** Wraps an SDK key so the controller never touches the SDK. */
function handleOf(a: KeyAction<Settings>): KeyHandle {
	return {
		id: a.id,
		setImage: (svg) => a.setImage(toDataUrl(svg)),
		showAlert: () => a.showAlert(),
	};
}

type Settings = Record<string, string | number | boolean | null | undefined>;

/** Shared behaviour: draw on appear, redraw on settings change, send on press. */
abstract class DeckKey extends SingletonAction<Settings> {
	constructor(protected readonly ctl: Controller) {
		super();
	}

	protected abstract specFor(settings: Settings): KeySpec;

	override onWillAppear(ev: WillAppearEvent<Settings>): void {
		if (!ev.action.isKey()) return;
		this.ctl.register(handleOf(ev.action), this.specFor(ev.payload.settings));
	}

	override onWillDisappear(ev: WillDisappearEvent<Settings>): void {
		this.ctl.unregister(ev.action.id);
	}

	override onDidReceiveSettings(ev: DidReceiveSettingsEvent<Settings>): void {
		this.ctl.update(ev.action.id, this.specFor(ev.payload.settings));
	}

	override async onKeyDown(ev: KeyDownEvent<Settings>): Promise<void> {
		await this.ctl.press(ev.action.id);
	}
}

@action({ UUID: "com.streamdesk.deck.scene" })
export class SceneAction extends DeckKey {
	protected specFor(s: Settings): KeySpec {
		return sceneSpec(s);
	}
}

@action({ UUID: "com.streamdesk.deck.auto" })
export class AutoAction extends DeckKey {
	protected specFor(): KeySpec {
		return { kind: "auto" };
	}
}

@action({ UUID: "com.streamdesk.deck.replay" })
export class ReplayAction extends DeckKey {
	protected specFor(): KeySpec {
		return { kind: "replay" };
	}
}

@action({ UUID: "com.streamdesk.deck.graphics" })
export class GraphicsAction extends DeckKey {
	protected specFor(): KeySpec {
		return { kind: "graphics" };
	}
}

@action({ UUID: "com.streamdesk.deck.break" })
export class BreakAction extends DeckKey {
	protected specFor(s: Settings): KeySpec {
		return breakSpec(s);
	}
}

@action({ UUID: "com.streamdesk.deck.panic" })
export class PanicAction extends DeckKey {
	protected specFor(): KeySpec {
		return { kind: "panic" };
	}
}
