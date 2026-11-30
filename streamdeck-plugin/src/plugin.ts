import streamDeck from "@elgato/streamdeck";

import { AutoAction, BreakAction, GraphicsAction, PanicAction, ReplayAction, SceneAction } from "./actions.js";
import { Controller } from "./controller.js";
import { DeckLink } from "./link.js";

const link = new DeckLink();
const controller = new Controller(link);

for (const a of [
	new SceneAction(controller),
	new AutoAction(controller),
	new ReplayAction(controller),
	new GraphicsAction(controller),
	new BreakAction(controller),
	new PanicAction(controller),
]) {
	streamDeck.actions.registerAction(a);
}

link.start();
controller.start();
streamDeck.connect();
