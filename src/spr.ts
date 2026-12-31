import { invoke } from '@tauri-apps/api/core';

export interface SprInfo {
	signature: number;
	spriteCount: number;
	extended: boolean;
	fileSize: number;
}

export interface OpenFile extends SprInfo {
	path: string;
	/** cache-buster for protocol URLs, set at open time */
	version: number;
}

// Same scheme resolution as SpriteForge's spriteAtlas.ts
const isWindows = navigator.userAgent.includes('Windows');
export const protocolBase = isWindows ? 'http://spr.localhost' : 'spr://localhost';

export async function openSpr(path: string): Promise<OpenFile> {
	const info = await invoke<SprInfo>('open_spr', { path });
	return { ...info, path, version: Date.now() };
}

export async function closeSpr(path: string): Promise<void> {
	await invoke('close_spr', { path });
}

// ---------- .dat (things) ----------

export type ThingCategory = 'item' | 'outfit' | 'effect' | 'missile';

/** Parser/writer layout the auto-detection settled on for an open .dat. */
export interface DatConfig {
	version: number;
	extended: boolean;
	frameDurations: boolean;
	frameGroups: boolean;
	vliAttrs: boolean;
}

export interface DatInfo {
	signature: number;
	version: number;
	itemFirstId: number;
	itemLastId: number;
	outfitCount: number;
	effectCount: number;
	missileCount: number;
	config: DatConfig;
}

export interface OpenDat extends DatInfo {
	path: string;
	/** cache-buster for protocol URLs, set at open time */
	cacheKey: number;
}

export interface ThingSummary {
	id: number;
	width: number;
	height: number;
	layers: number;
	patternX: number;
	patternY: number;
	patternZ: number;
	frames: number;
	animateAlways: boolean;
	/** Names of the thing's attribute flags (e.g. "stackable", "light"). */
	propNames: string[];
	name?: string;
}

export interface ThingProp {
	name: string;
	value?: string;
}

// ---------- Lossless editing model (mirrors dat.rs) ----------

export type AttrKind = 'none' | 'u16' | 'u16x2' | 'market' | 'bones' | 'str' | 'raw';

export interface MarketValue {
	category: number;
	tradeAs: number;
	showAs: number;
	name: string;
	profession: number;
	level: number;
}

/** One .dat attribute in file order; `raw` is the original payload, reused on save while the typed value is unchanged. */
export interface ThingAttr {
	id: number;
	name: string;
	kind: AttrKind;
	num?: number;
	pair?: [number, number];
	text?: string;
	market?: MarketValue;
	bones?: [number, number][];
	raw?: number[];
}

export interface Animation {
	/** 0 = asynchronous, 1 = synchronous. */
	mode: number;
	/** 0 = infinite, >0 = loop count, <0 = ping-pong. */
	loopCount: number;
	/** -1 = random start frame. */
	startFrame: number;
	/** [min, max] milliseconds per frame. */
	durations: [number, number][];
}

export interface FrameGroup {
	groupType: number;
	width: number;
	height: number;
	exactSize: number;
	layers: number;
	patternX: number;
	patternY: number;
	patternZ: number;
	frames: number;
	animation?: Animation;
	spriteIndex: number[];
}

export interface FlagSpec {
	id: number;
	name: string;
	kind: AttrKind;
}

export interface ThingDetail extends ThingSummary {
	exactSize: number;
	spriteIndex: number[];
	props: ThingProp[];
	isOutfit: boolean;
	attrs: ThingAttr[];
	groups: FrameGroup[];
}

export interface FilePair {
	spr: string | null;
	dat: string | null;
	/** From sibling `.otfi`; when true, sprites use RGBA decompression. */
	transparency?: boolean | null;
	otb?: string | null;
	xml?: string | null;
}

export interface OtbInfo {
	path: string;
	itemCount: number;
	majorVersion: number;
	minorVersion: number;
	buildNumber: number;
}

export interface XmlInfo {
	path: string;
	itemCount: number;
}

export type OtbAttrKind = 'u8' | 'u16' | 'str' | 'light' | 'bytes';

export interface OtbAttr {
	attr: number;
	kind: OtbAttrKind;
	num?: number;
	text?: string;
	pair?: [number, number];
	raw: number[];
}

export interface OtbItem {
	index: number;
	serverId: number;
	clientId: number;
	group: number;
	flags: number;
	attrs: OtbAttr[];
}

export type XmlChild =
	| ({ kind: 'element' } & XmlElement)
	| { kind: 'comment'; text: string }
	| { kind: 'text'; text: string };

export interface XmlElement {
	name: string;
	/** Attributes in document order as [key, value]. */
	attrs: [string, string][];
	children: XmlChild[];
}

export interface XmlItem {
	index: number;
	id?: number;
	fromId?: number;
	toId?: number;
	element: XmlElement;
}

export interface DirtyState {
	dat: boolean;
	spr: boolean;
	otb: boolean;
	xml: boolean;
}

export interface ReplaceOutcome {
	thing: ThingDetail;
	resized: boolean;
	wholeSheet: boolean;
	replacedInPlace: number;
	allocated: number;
	spriteCount: number;
}

export async function openOtb(path: string): Promise<OtbInfo> {
	return invoke<OtbInfo>('open_otb', { path });
}

export async function closeOtb(path: string): Promise<void> {
	await invoke('close_otb', { path });
}

export async function openItemsXml(path: string): Promise<XmlInfo> {
	return invoke<XmlInfo>('open_items_xml', { path });
}

export async function closeItemsXml(path: string): Promise<void> {
	await invoke('close_items_xml', { path });
}

export async function getFlagSpecs(path: string): Promise<FlagSpec[]> {
	return invoke<FlagSpec[]>('get_flag_specs', { path });
}

export async function updateThing(
	path: string,
	category: ThingCategory,
	id: number,
	attrs: ThingAttr[],
	groups: FrameGroup[]
): Promise<ThingDetail> {
	return invoke<ThingDetail>('update_thing', { path, category, id, attrs, groups });
}

/** Applies an image file to a thing's cell (or whole sheet / resized footprint, by image size). */
export async function replaceThingSprites(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	id: number,
	cell: { frame: number; dir: number; diry: number; patz: number; layer: number },
	imagePath: string,
	transparent: boolean
): Promise<ReplaceOutcome> {
	return invoke<ReplaceOutcome>('replace_thing_sprites', {
		sprPath,
		datPath,
		category,
		id,
		...cell,
		imagePath,
		transparent
	});
}

/** Imports a single 32×32 image as sprite `spriteId` (or a fresh id when shared); returns the id to store. */
export async function importSprite(
	sprPath: string,
	datPath: string,
	spriteId: number,
	imagePath: string,
	transparent: boolean
): Promise<number> {
	return invoke<number>('import_sprite', { sprPath, datPath, spriteId, imagePath, transparent });
}

export async function getServerItems(path: string, clientId: number): Promise<OtbItem[]> {
	return invoke<OtbItem[]>('get_server_items', { path, clientId });
}

export async function updateOtbItem(
	path: string,
	index: number,
	edit: { group: number; flags: number; attrs: OtbAttr[] }
): Promise<OtbItem> {
	return invoke<OtbItem>('update_otb_item', { path, index, edit });
}

export async function addOtbItem(path: string, clientId: number): Promise<OtbItem> {
	return invoke<OtbItem>('add_otb_item', { path, clientId });
}

export async function getXmlItems(path: string, serverId: number): Promise<XmlItem[]> {
	return invoke<XmlItem[]>('get_xml_items', { path, serverId });
}

export async function updateXmlItem(path: string, index: number, element: XmlElement): Promise<XmlItem> {
	return invoke<XmlItem>('update_xml_item', { path, index, element });
}

export async function addXmlItem(path: string, serverId: number, name: string): Promise<XmlItem> {
	return invoke<XmlItem>('add_xml_item', { path, serverId, name });
}

export interface AssetPaths {
	sprPath?: string;
	datPath?: string;
	otbPath?: string;
	xmlPath?: string;
}

export async function getDirty(paths: AssetPaths): Promise<DirtyState> {
	return invoke<DirtyState>('get_dirty', { ...paths });
}

export interface SaveResult {
	saved: string[];
	sprInfo?: SprInfo;
}

/** Writes every open asset that has in-memory edits; untouched files are not rewritten. */
export async function saveChanged(paths: AssetPaths): Promise<SaveResult> {
	return invoke<SaveResult>('save_changed', { ...paths });
}

/** PNG url of one raw sprite (a 1-column atlas). */
export function spriteUrl(spr: OpenFile, id: number, transparent: boolean): string {
	const q = new URLSearchParams({
		path: spr.path,
		ids: String(id),
		cols: '1',
		transparent: transparent ? '1' : '0',
		v: String(spr.version)
	});
	return `${protocolBase}/atlas.png?${q.toString()}`;
}

export async function probePair(path: string): Promise<FilePair> {
	return invoke<FilePair>('probe_pair', { path });
}

export async function openDat(path: string): Promise<OpenDat> {
	const info = await invoke<DatInfo>('open_dat', { path });
	return { ...info, path, cacheKey: Date.now() };
}

export async function closeDat(path: string): Promise<void> {
	await invoke('close_dat', { path });
}

export async function getThings(path: string, category: ThingCategory): Promise<ThingSummary[]> {
	return invoke<ThingSummary[]>('get_things', { path, category });
}

export async function getThing(path: string, category: ThingCategory, id: number): Promise<ThingDetail> {
	return invoke<ThingDetail>('get_thing', { path, category, id });
}

/** Exports a thing as PNG. When `unique` is set, the backend appends " (2)", " (3)", …
 *  to `outPath` if a file already exists there, and returns the path actually written. */
export async function exportThing(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	id: number,
	mode: 'image' | 'sheet',
	transparent: boolean,
	outPath: string,
	unique?: boolean,
	addons?: number
): Promise<string> {
	return invoke<string>('export_thing', { sprPath, datPath, category, id, mode, addons, transparent, outPath, unique });
}

/** Exports a thing's animation as a looping GIF. `dir` selects the outfit
 *  direction (0=N, 1=E, 2=S, 3=W); ignored for things without directions.
 *  `skipFirstFrame` leaves out frame 0 (an outfit's standing pose). `allDirs`
 *  renders every direction side by side in each frame (outfits). */
export async function exportThingGif(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	id: number,
	dir: number | undefined,
	skipFirstFrame: boolean,
	transparent: boolean,
	outPath: string,
	unique?: boolean,
	addons?: number,
	allDirs?: boolean
): Promise<string> {
	return invoke<string>('export_thing_gif', {
		sprPath,
		datPath,
		category,
		id,
		dir,
		addons,
		skipFirstFrame,
		allDirs,
		transparent,
		outPath,
		unique
	});
}

export interface ExportThingsResult {
	exported: number;
	failed: number[];
}

export async function exportThings(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	ids: number[],
	mode: 'image' | 'sheet',
	transparent: boolean,
	outDir: string,
	unique?: boolean,
	addons?: number
): Promise<ExportThingsResult> {
	return invoke<ExportThingsResult>('export_things', {
		sprPath,
		datPath,
		category,
		ids,
		mode,
		addons,
		transparent,
		outDir,
		unique
	});
}

/** Exports several animated things as individual looping GIFs into `outDir`.
 *  Outfits get every direction side by side; `skipFirstFrame` applies to
 *  outfits only. Single-frame ids are reported in `failed`. */
export async function exportThingsGif(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	ids: number[],
	skipFirstFrame: boolean,
	transparent: boolean,
	outDir: string,
	unique?: boolean,
	addons?: number
): Promise<ExportThingsResult> {
	return invoke<ExportThingsResult>('export_things_gif', {
		sprPath,
		datPath,
		category,
		ids,
		addons,
		skipFirstFrame,
		transparent,
		outDir,
		unique
	});
}

export type SheetAlign = 'start' | 'center' | 'end';

/** Layout options for a combined spritesheet — how each thing's sheet is arranged in the grid. */
export interface CombinedSheetLayout {
	/** Number of columns; sheets flow left-to-right, top-to-bottom. 1 = vertical, ids.length = horizontal. */
	columns: number;
	/** Transparent padding in pixels between adjacent cells. */
	spacing: number;
	/** How each sheet is aligned within its (possibly larger) grid cell. */
	align: SheetAlign;
}

/** Exports several things into one combined spritesheet PNG using the given grid layout. */
export async function exportThingsSheet(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	ids: number[],
	transparent: boolean,
	layout: CombinedSheetLayout,
	outPath: string,
	unique?: boolean
): Promise<string> {
	return invoke<string>('export_things_sheet', {
		sprPath,
		datPath,
		category,
		ids,
		transparent,
		columns: layout.columns,
		spacing: layout.spacing,
		align: layout.align,
		outPath,
		unique
	});
}

/** Exports several things as individual PNGs into a zip archive. */
export async function exportThingsToZip(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	ids: number[],
	mode: 'image' | 'sheet',
	transparent: boolean,
	outPath: string,
	unique?: boolean,
	addons?: number
): Promise<string> {
	return invoke<string>('export_things_to_zip', {
		sprPath,
		datPath,
		category,
		ids,
		mode,
		addons,
		transparent,
		outPath,
		unique
	});
}

/** Exports several things into one combined spritesheet PNG and saves it in a zip archive. */
export async function exportCombinedSheetToZip(
	sprPath: string,
	datPath: string,
	category: ThingCategory,
	ids: number[],
	transparent: boolean,
	layout: CombinedSheetLayout,
	outPath: string,
	unique?: boolean
): Promise<string> {
	return invoke<string>('export_combined_sheet_to_zip', {
		sprPath,
		datPath,
		category,
		ids,
		transparent,
		columns: layout.columns,
		spacing: layout.spacing,
		align: layout.align,
		outPath,
		unique
	});
}

export function thingUrl(
	spr: OpenFile,
	dat: OpenDat,
	category: ThingCategory,
	id: number,
	transparent: boolean,
	frame?: number,
	dir?: number,
	diry?: number,
	patz?: number,
	/** Outfit addon bitmask blended over the base: 1 = first addon, 2 = second. */
	addons?: number
): string {
	const q = new URLSearchParams({
		path: spr.path,
		dat: dat.path,
		cat: category,
		id: String(id),
		transparent: transparent ? '1' : '0',
		v: String(dat.cacheKey)
	});
	if (frame !== undefined) q.set('frame', String(frame));
	if (dir !== undefined) q.set('dir', String(dir));
	if (diry !== undefined) q.set('diry', String(diry));
	if (patz !== undefined) q.set('patz', String(patz));
	if (addons) q.set('addons', String(addons));
	return `${protocolBase}/thing.png?${q.toString()}`;
}

/** Row atlas: one cell×cell square per id, laid out horizontally. */
export function thingsRowUrl(
	spr: OpenFile,
	dat: OpenDat,
	category: ThingCategory,
	ids: number[],
	cell: number,
	transparent: boolean,
	frame = 0,
	animate = false,
	addons = 0
): string {
	const q = new URLSearchParams({
		path: spr.path,
		dat: dat.path,
		cat: category,
		ids: ids.join(','),
		cell: String(cell),
		transparent: transparent ? '1' : '0',
		frame: String(frame),
		anim: animate ? '1' : '0',
		v: String(dat.cacheKey)
	});
	if (addons) q.set('addons', String(addons));
	return `${protocolBase}/things.png?${q.toString()}`;
}

export async function exportSprites(
	path: string,
	ids: number[],
	cols: number,
	transparent: boolean,
	outPath: string,
	unique?: boolean
): Promise<string> {
	return invoke<string>('export_sprites', { path, ids, cols, transparent, outPath, unique });
}

export async function fetchFlags(file: OpenFile): Promise<Uint8Array> {
	const q = new URLSearchParams({ path: file.path, v: String(file.version) });
	const res = await fetch(`${protocolBase}/flags.bin?${q}`);
	if (!res.ok) throw new Error(await res.text());
	return new Uint8Array(await res.arrayBuffer());
}

/** Atlas PNG url for a row of sprites; uses start/count when ids are contiguous. */
export function atlasUrl(file: OpenFile, ids: number[], transparent: boolean): string {
	const q = new URLSearchParams({
		path: file.path,
		cols: String(ids.length),
		transparent: transparent ? '1' : '0',
		v: String(file.version)
	});
	let contiguous = true;
	for (let i = 1; i < ids.length; i++) {
		if (ids[i] !== ids[i - 1] + 1) {
			contiguous = false;
			break;
		}
	}
	if (contiguous) {
		q.set('start', String(ids[0]));
		q.set('count', String(ids.length));
	} else {
		q.set('ids', ids.join(','));
	}
	return `${protocolBase}/atlas.png?${q.toString()}`;
}

/** Parses a search query like "100", "100-250", "13,50-60" into sorted unique ids (capped by count). */
export function parseSearch(query: string, count: number): number[] | null {
	const trimmed = query.trim();
	if (!trimmed) return null;

	const ids = new Set<number>();
	for (const token of trimmed.split(/[,;\s]+/)) {
		if (!token) continue;
		const range = token.match(/^(\d+)\s*-\s*(\d+)$/);
		if (range) {
			let a = parseInt(range[1], 10);
			let b = parseInt(range[2], 10);
			if (a > b) [a, b] = [b, a];
			a = Math.max(1, a);
			b = Math.min(count, b);
			for (let id = a; id <= b; id++) ids.add(id);
		} else if (/^\d+$/.test(token)) {
			const id = parseInt(token, 10);
			if (id >= 1 && id <= count) ids.add(id);
		}
	}
	return [...ids].sort((a, b) => a - b);
}
