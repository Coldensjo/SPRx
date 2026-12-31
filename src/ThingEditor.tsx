import { useCallback, useEffect, useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, Copy, Plus, Trash2 } from 'lucide-react';
import {
	addOtbItem,
	addXmlItem,
	Animation,
	AttrKind,
	FlagSpec,
	FrameGroup,
	getServerItems,
	getXmlItems,
	OpenDat,
	OpenFile,
	OtbAttr,
	OtbAttrKind,
	OtbInfo,
	OtbItem,
	spriteUrl,
	ThingAttr,
	ThingCategory,
	ThingDetail,
	updateOtbItem,
	updateThing,
	updateXmlItem,
	XmlChild,
	XmlElement,
	XmlInfo,
	XmlItem
} from './spr';
import type { Toast } from './App';

/** Which cell of a thing the sprite editor (and image drops) target. */
export interface EditCell {
	frame: number;
	dir: number;
	diry: number;
	patz: number;
	layer: number;
}

// ---------- Geometry helpers (mirror dat.rs) ----------

function groupBlock(g: FrameGroup): number {
	return g.width * g.height * g.layers * g.patternX * g.patternY * g.patternZ;
}

export function groupSlot(
	g: FrameGroup,
	frame: number,
	pz: number,
	py: number,
	px: number,
	layer: number,
	ty: number,
	tx: number
): number {
	return (
		(((((frame * g.patternZ + pz) * g.patternY + py) * g.patternX + px) * g.layers + layer) * g.height + ty) *
			g.width +
		tx
	);
}

/** Maps a frame of the merged render view to (group index, frame within that group). */
export function mergedFrameToGroup(detail: ThingDetail, frame: number): [number, number] {
	const base = Math.max(...detail.groups.map(groupBlock));
	let offset = 0;
	for (let i = 0; i < detail.groups.length; i++) {
		const g = detail.groups[i];
		if (groupBlock(g) !== base) continue;
		if (frame < offset + g.frames) return [i, frame - offset];
		offset += g.frames;
	}
	return [0, 0];
}

/** Rebuilds a group's sprite index for new geometry, keeping every slot that still exists. */
function reshapeGroup(old: FrameGroup, next: Omit<FrameGroup, 'spriteIndex'>): FrameGroup {
	const g: FrameGroup = { ...next, spriteIndex: [] };
	const index = new Array<number>(groupBlock(g) * g.frames).fill(0);
	for (let f = 0; f < Math.min(g.frames, old.frames); f++)
		for (let pz = 0; pz < Math.min(g.patternZ, old.patternZ); pz++)
			for (let py = 0; py < Math.min(g.patternY, old.patternY); py++)
				for (let px = 0; px < Math.min(g.patternX, old.patternX); px++)
					for (let l = 0; l < Math.min(g.layers, old.layers); l++)
						for (let ty = 0; ty < Math.min(g.height, old.height); ty++)
							for (let tx = 0; tx < Math.min(g.width, old.width); tx++) {
								index[groupSlot(g, f, pz, py, px, l, ty, tx)] =
									old.spriteIndex[groupSlot(old, f, pz, py, px, l, ty, tx)] ?? 0;
							}
	g.spriteIndex = index;
	// Keep the per-frame duration table in step with the frame count.
	if (g.frames > 1) {
		const anim: Animation = g.animation ?? { mode: 0, loopCount: 0, startFrame: 0, durations: [] };
		const durations = anim.durations.slice(0, g.frames);
		while (durations.length < g.frames) durations.push([500, 500]);
		g.animation = { ...anim, durations };
	} else {
		delete g.animation;
	}
	return g;
}

// ---------- Small committed inputs ----------

/** Number input that commits on blur/Enter (so partial typing never fires an update). */
function NumField({
	value,
	min,
	max,
	onCommit,
	disabled,
	title,
	width
}: {
	value: number;
	min?: number;
	max?: number;
	onCommit: (v: number) => void;
	disabled?: boolean;
	title?: string;
	width?: number;
}) {
	const [text, setText] = useState(String(value));
	useEffect(() => setText(String(value)), [value]);
	const commit = () => {
		const n = parseInt(text, 10);
		if (Number.isNaN(n)) {
			setText(String(value));
			return;
		}
		const clamped = Math.max(min ?? -Infinity, Math.min(max ?? Infinity, n));
		setText(String(clamped));
		if (clamped !== value) onCommit(clamped);
	};
	return (
		<input
			className="ss-edit-input mono"
			type="text"
			inputMode="numeric"
			value={text}
			disabled={disabled}
			title={title}
			style={width ? { width } : undefined}
			onChange={e => setText(e.target.value)}
			onBlur={commit}
			onKeyDown={e => {
				if (e.key === 'Enter') (e.target as HTMLInputElement).blur();
				if (e.key === 'Escape') setText(String(value));
			}}
			spellCheck={false}
		/>
	);
}

function TextField({
	value,
	onCommit,
	placeholder,
	mono,
	title
}: {
	value: string;
	onCommit: (v: string) => void;
	placeholder?: string;
	mono?: boolean;
	title?: string;
}) {
	const [text, setText] = useState(value);
	useEffect(() => setText(value), [value]);
	return (
		<input
			className={`ss-edit-input${mono ? ' mono' : ''}`}
			type="text"
			value={text}
			placeholder={placeholder}
			title={title}
			onChange={e => setText(e.target.value)}
			onBlur={() => {
				if (text !== value) onCommit(text);
			}}
			onKeyDown={e => {
				if (e.key === 'Enter') (e.target as HTMLInputElement).blur();
				if (e.key === 'Escape') setText(value);
			}}
			spellCheck={false}
		/>
	);
}

function Section({
	title,
	subtitle,
	open,
	onToggle,
	children
}: {
	title: string;
	subtitle?: string;
	open: boolean;
	onToggle: () => void;
	children: React.ReactNode;
}) {
	return (
		<div className="ss-edit-section">
			<button className="ss-edit-section-head" onClick={onToggle}>
				{open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
				<span>{title}</span>
				{subtitle && <span className="ss-edit-section-sub">{subtitle}</span>}
			</button>
			{open && <div className="ss-edit-section-body">{children}</div>}
		</div>
	);
}

// ---------- Flag helpers ----------

function defaultAttr(spec: FlagSpec): ThingAttr {
	const a: ThingAttr = { id: spec.id, name: spec.name, kind: spec.kind };
	switch (spec.kind) {
		case 'u16':
			a.num = spec.name === 'ground' ? 100 : 0;
			break;
		case 'u16x2':
			a.pair = spec.name === 'light' ? [7, 215] : spec.name === 'offset' ? [8, 8] : [0, 0];
			break;
		case 'str':
			a.text = '';
			break;
		case 'market':
			a.market = { category: 0, tradeAs: 0, showAs: 0, name: '', profession: 0, level: 0 };
			break;
		case 'bones':
			a.bones = [
				[0, 0],
				[0, 0],
				[0, 0],
				[0, 0]
			];
			break;
		case 'raw':
			a.raw = [];
			break;
	}
	return a;
}

/** Inserts keeping ascending-id position relative to existing attrs (existing order is never changed). */
function insertAttr(attrs: ThingAttr[], attr: ThingAttr): ThingAttr[] {
	let pos = attrs.length;
	for (let i = attrs.length - 1; i >= 0; i--) {
		if (attrs[i].id < attr.id) {
			pos = i + 1;
			break;
		}
		if (i === 0) pos = 0;
	}
	const next = attrs.slice();
	next.splice(pos, 0, attr);
	return next;
}

const KIND_LABEL: Record<AttrKind, string> = {
	none: '',
	u16: 'value',
	u16x2: 'two values',
	market: 'market data',
	bones: 'bones',
	str: 'text',
	raw: 'raw bytes'
};

// ---------- OTB tables (TFS items.otb) ----------

const OTB_GROUPS = [
	'none',
	'ground',
	'container',
	'weapon',
	'ammunition',
	'armor',
	'charges',
	'teleport',
	'magic field',
	'writeable',
	'key',
	'splash',
	'fluid',
	'door',
	'deprecated'
];

const OTB_FLAGS: [number, string][] = [
	[0, 'unpassable'],
	[1, 'blockMissiles'],
	[2, 'blockPathfinder'],
	[3, 'hasElevation'],
	[4, 'multiUse'],
	[5, 'pickupable'],
	[6, 'movable'],
	[7, 'stackable'],
	[8, 'floorChangeDown'],
	[9, 'floorChangeNorth'],
	[10, 'floorChangeEast'],
	[11, 'floorChangeSouth'],
	[12, 'floorChangeWest'],
	[13, 'alwaysOnTop'],
	[14, 'readable'],
	[15, 'rotatable'],
	[16, 'hangable'],
	[17, 'hookSouth'],
	[18, 'hookEast'],
	[19, 'cannotDecay'],
	[20, 'allowDistRead'],
	[21, 'unused'],
	[22, 'clientCharges'],
	[23, 'ignoreLook'],
	[24, 'animation'],
	[25, 'fullGround'],
	[26, 'forceUse']
];

const OTB_ATTR_NAMES: Record<number, string> = {
	0x10: 'serverId',
	0x11: 'clientId',
	0x12: 'name',
	0x13: 'description',
	0x14: 'speed',
	0x15: 'slot',
	0x16: 'maxItems',
	0x17: 'weight',
	0x18: 'weapon',
	0x19: 'ammunition',
	0x1a: 'armor',
	0x1b: 'magicLevel',
	0x1c: 'magicFieldType',
	0x1d: 'writeable',
	0x1e: 'rotateTo',
	0x1f: 'decay',
	0x20: 'spriteHash',
	0x21: 'minimapColor',
	0x22: 'maxReadWriteChars',
	0x23: 'maxReadChars',
	0x24: 'light2',
	0x25: 'decay2',
	0x26: 'weapon2',
	0x27: 'ammunition2',
	0x28: 'armor2',
	0x29: 'writeable2',
	0x2a: 'light',
	0x2b: 'topOrder',
	0x2c: 'writeable3',
	0x2d: 'wareId',
	0x2e: 'classification'
};

/** Attributes the editor can create with a typed value. */
const OTB_ADDABLE: [number, OtbAttrKind][] = [
	[0x12, 'str'],
	[0x13, 'str'],
	[0x14, 'u16'],
	[0x15, 'u8'],
	[0x16, 'u16'],
	[0x1e, 'u16'],
	[0x21, 'u16'],
	[0x22, 'u16'],
	[0x23, 'u16'],
	[0x2a, 'light'],
	[0x2b, 'u8'],
	[0x2d, 'u16'],
	[0x2e, 'u8']
];

function otbAttrName(attr: number): string {
	return OTB_ATTR_NAMES[attr] ?? `attr 0x${attr.toString(16).toUpperCase().padStart(2, '0')}`;
}

function hex(bytes: number[]): string {
	return bytes.map(b => b.toString(16).padStart(2, '0')).join('');
}

function hasProp(detail: ThingDetail, name: string): boolean {
	return detail.attrs.some(a => a.name === name);
}

function propNum(detail: ThingDetail, name: string): number | undefined {
	return detail.attrs.find(a => a.name === name)?.num;
}

/**
 * Derives the OTB item's group, flags and mirrored attributes (speed, light,
 * minimap color, top order, read/write lengths) from the client thing, the
 * way Item Editor's "reload from client" does. Attribute order is preserved;
 * mirrored attributes are updated in place or appended.
 */
function syncOtbFromDat(item: OtbItem, detail: ThingDetail): { group: number; flags: number; attrs: OtbAttr[] } {
	let group = item.group;
	if (hasProp(detail, 'ground')) group = 1;
	else if (hasProp(detail, 'container')) group = 2;
	else if (hasProp(detail, 'fluidContainer')) group = 12;
	else if (hasProp(detail, 'fluid')) group = 11;
	else if (hasProp(detail, 'writable') || hasProp(detail, 'writableOnce')) group = 9;
	else if (group !== 14 && group <= 2) group = 0;

	const bit = (n: number, on: boolean) => (on ? 1 << n : 0);
	let flags = item.flags & ((1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 19) | (1 << 20) | (1 << 21));
	flags |= bit(0, hasProp(detail, 'unpassable'));
	flags |= bit(1, hasProp(detail, 'blockMissile'));
	flags |= bit(2, hasProp(detail, 'blockPathfind'));
	flags |= bit(3, hasProp(detail, 'elevation'));
	flags |= bit(4, hasProp(detail, 'multiUse'));
	flags |= bit(5, hasProp(detail, 'pickupable'));
	flags |= bit(6, !hasProp(detail, 'unmoveable'));
	flags |= bit(7, hasProp(detail, 'stackable'));
	flags |= bit(13, hasProp(detail, 'onTop') || hasProp(detail, 'onBottom') || hasProp(detail, 'groundBorder'));
	flags |= bit(14, hasProp(detail, 'writable') || hasProp(detail, 'writableOnce'));
	flags |= bit(15, hasProp(detail, 'rotatable'));
	flags |= bit(16, hasProp(detail, 'hangable'));
	flags |= bit(17, hasProp(detail, 'vertical'));
	flags |= bit(18, hasProp(detail, 'horizontal'));
	flags |= bit(22, hasProp(detail, 'hasCharges') || hasProp(detail, 'chargeable'));
	flags |= bit(23, hasProp(detail, 'ignoreLook'));
	flags |= bit(24, detail.frames > 1);
	flags |= bit(25, hasProp(detail, 'fullGround'));
	flags |= bit(26, hasProp(detail, 'forceUse'));

	const attrs = item.attrs.map(a => ({ ...a }));
	const put = (attr: number, kind: OtbAttrKind, value: Partial<OtbAttr>) => {
		const i = attrs.findIndex(a => a.attr === attr);
		const next: OtbAttr = { attr, kind, raw: [], ...(i >= 0 ? attrs[i] : {}), ...value };
		next.kind = kind;
		if (i >= 0) attrs[i] = next;
		else attrs.push(next);
	};
	const drop = (attr: number) => {
		const i = attrs.findIndex(a => a.attr === attr);
		if (i >= 0) attrs.splice(i, 1);
	};
	const speed = propNum(detail, 'ground');
	if (speed !== undefined) put(0x14, 'u16', { num: speed });
	else drop(0x14);
	const light = detail.attrs.find(a => a.name === 'light')?.pair;
	if (light) put(0x2a, 'light', { pair: [light[0], light[1]] });
	else drop(0x2a);
	const minimap = propNum(detail, 'miniMap');
	if (minimap !== undefined) put(0x21, 'u16', { num: minimap });
	else drop(0x21);
	const rw = propNum(detail, 'writable');
	if (rw !== undefined) put(0x22, 'u16', { num: rw });
	else drop(0x22);
	const ro = propNum(detail, 'writableOnce');
	if (ro !== undefined) put(0x23, 'u16', { num: ro });
	else drop(0x23);
	const top = hasProp(detail, 'groundBorder') ? 1 : hasProp(detail, 'onBottom') ? 2 : hasProp(detail, 'onTop') ? 3 : 0;
	if (top) put(0x2b, 'u8', { num: top });
	else drop(0x2b);
	const ware = detail.attrs.find(a => a.name === 'market')?.market?.tradeAs;
	if (ware) put(0x2d, 'u16', { num: ware });
	return { group, flags, attrs };
}

// ---------- Component ----------

interface Props {
	spr: OpenFile;
	dat: OpenDat;
	category: ThingCategory;
	detail: ThingDetail;
	transparent: boolean;
	flagSpecs: FlagSpec[];
	cell: EditCell;
	onCellChange: (cell: EditCell) => void;
	/** Called with the refreshed thing after any successful .dat edit. */
	onThingChanged: (thing: ThingDetail) => void;
	/** Called after an .otb / items.xml edit so dirty indicators refresh. */
	onServerEdited: () => void;
	otb: OtbInfo | null;
	xml: XmlInfo | null;
	/** Sprite slot currently under an image drag (index into the group's sprite index). */
	dropSlot: number | null;
	showToast: (kind: Toast['kind'], msg: string) => void;
}

const SLOT_PX = 40;

export default function ThingEditor({
	spr,
	dat,
	category,
	detail,
	transparent,
	flagSpecs,
	cell,
	onCellChange,
	onThingChanged,
	onServerEdited,
	otb,
	xml,
	dropSlot,
	showToast
}: Props) {
	const [open, setOpen] = useState<Record<string, boolean>>({
		geometry: true,
		animation: true,
		sprites: true,
		flags: true,
		otb: true,
		xml: true
	});
	const toggle = (k: string) => setOpen(o => ({ ...o, [k]: !o[k] }));
	const [groupIdx, setGroupIdx] = useState(0);
	useEffect(() => {
		const [gi] = mergedFrameToGroup(detail, cell.frame);
		setGroupIdx(gi);
	}, [detail.id, detail.groups.length, cell.frame, detail]);

	const group = detail.groups[Math.min(groupIdx, detail.groups.length - 1)];
	const [, localFrame] = mergedFrameToGroup(detail, cell.frame);
	const cfg = dat.config;
	const isItem = category === 'item';

	const commitThing = useCallback(
		async (attrs: ThingAttr[], groups: FrameGroup[]) => {
			try {
				const updated = await updateThing(dat.path, category, detail.id, attrs, groups);
				onThingChanged(updated);
			} catch (e) {
				showToast('error', String(e));
			}
		},
		[dat.path, category, detail.id, onThingChanged, showToast]
	);

	const commitGroup = useCallback(
		(next: FrameGroup) => {
			const groups = detail.groups.slice();
			groups[groupIdx] = next;
			void commitThing(detail.attrs, groups);
		},
		[detail, groupIdx, commitThing]
	);

	const setGeometry = (patch: Partial<Omit<FrameGroup, 'spriteIndex'>>) => {
		const next = { ...group, ...patch };
		const w = next.width;
		const h = next.height;
		if ((w > 1 || h > 1) && patch.width !== undefined && group.width === 1 && group.height === 1) {
			next.exactSize = 32 * Math.max(w, h);
		}
		if (w === 1 && h === 1) next.exactSize = 32;
		const total = next.width * next.height * next.layers * next.patternX * next.patternY * next.patternZ * next.frames;
		if (total > 4096) {
			showToast('error', `That geometry needs ${total} sprites (max 4096)`);
			return;
		}
		commitGroup(reshapeGroup(group, next));
	};

	const setAnimation = (patch: Partial<Animation>) => {
		const anim: Animation = group.animation ?? { mode: 0, loopCount: 0, startFrame: 0, durations: [] };
		commitGroup({ ...group, animation: { ...anim, ...patch } });
	};

	const setSlotId = (slot: number, id: number) => {
		const index = group.spriteIndex.slice();
		index[slot] = id;
		commitGroup({ ...group, spriteIndex: index });
	};

	// Clamp the edit cell whenever the geometry shrinks under it.
	useEffect(() => {
		const clamped: EditCell = {
			frame: Math.min(cell.frame, Math.max(0, detail.frames - 1)),
			dir: Math.min(cell.dir, group.patternX - 1),
			diry: Math.min(cell.diry, group.patternY - 1),
			patz: Math.min(cell.patz, group.patternZ - 1),
			layer: Math.min(cell.layer, group.layers - 1)
		};
		if (
			clamped.frame !== cell.frame ||
			clamped.dir !== cell.dir ||
			clamped.diry !== cell.diry ||
			clamped.patz !== cell.patz ||
			clamped.layer !== cell.layer
		) {
			onCellChange(clamped);
		}
	}, [cell, detail.frames, group.patternX, group.patternY, group.patternZ, group.layers, onCellChange]);

	// ---- flags ----
	const specsById = useMemo(() => new Map(flagSpecs.map(s => [s.id, s])), [flagSpecs]);
	const sortedSpecs = useMemo(() => flagSpecs.slice().sort((a, b) => a.id - b.id), [flagSpecs]);
	const unknownAttrs = detail.attrs.filter(a => !specsById.has(a.id));

	const toggleFlag = (spec: FlagSpec, on: boolean) => {
		const attrs = on
			? insertAttr(detail.attrs, defaultAttr(spec))
			: detail.attrs.filter(a => a.id !== spec.id);
		void commitThing(attrs, detail.groups);
	};

	const setAttrValue = (id: number, patch: Partial<ThingAttr>) => {
		const attrs = detail.attrs.map(a => (a.id === id ? { ...a, ...patch } : a));
		void commitThing(attrs, detail.groups);
	};

	// ---- OTB ----
	const [serverItems, setServerItems] = useState<OtbItem[]>([]);
	const [otbError, setOtbError] = useState<string | null>(null);
	const loadOtb = useCallback(async () => {
		if (!otb || !isItem) {
			setServerItems([]);
			return;
		}
		try {
			setServerItems(await getServerItems(otb.path, detail.id));
			setOtbError(null);
		} catch (e) {
			setOtbError(String(e));
		}
	}, [otb, isItem, detail.id]);
	useEffect(() => {
		void loadOtb();
	}, [loadOtb]);

	const commitOtb = async (item: OtbItem, edit: { group: number; flags: number; attrs: OtbAttr[] }) => {
		if (!otb) return;
		try {
			const updated = await updateOtbItem(otb.path, item.index, edit);
			setServerItems(list => list.map(i => (i.index === updated.index ? updated : i)));
			onServerEdited();
		} catch (e) {
			showToast('error', String(e));
		}
	};

	const otbEditAttrs = (item: OtbItem, attrs: OtbAttr[]) => commitOtb(item, { group: item.group, flags: item.flags, attrs });

	// ---- XML ----
	const [xmlItems, setXmlItems] = useState<Record<number, XmlItem[]>>({});
	const serverIds = useMemo(() => serverItems.map(i => i.serverId), [serverItems]);
	useEffect(() => {
		if (!xml || !isItem) {
			setXmlItems({});
			return;
		}
		let cancelled = false;
		(async () => {
			const next: Record<number, XmlItem[]> = {};
			for (const sid of serverIds) {
				try {
					next[sid] = await getXmlItems(xml.path, sid);
				} catch (e) {
					showToast('error', String(e));
				}
			}
			if (!cancelled) setXmlItems(next);
		})();
		return () => {
			cancelled = true;
		};
	}, [xml, isItem, serverIds, showToast]);

	const commitXml = async (sid: number, entry: XmlItem, element: XmlElement) => {
		if (!xml) return;
		try {
			const updated = await updateXmlItem(xml.path, entry.index, element);
			setXmlItems(m => ({ ...m, [sid]: (m[sid] ?? []).map(e => (e.index === updated.index ? updated : e)) }));
			onServerEdited();
		} catch (e) {
			showToast('error', String(e));
		}
	};

	// ---- sprite slot grid ----
	const cellSlots: { slot: number; id: number }[] = [];
	for (let r = 0; r < group.height; r++) {
		for (let c = 0; c < group.width; c++) {
			const tx = group.width - 1 - c;
			const ty = group.height - 1 - r;
			const slot = groupSlot(group, localFrame, cell.patz, cell.diry, cell.dir, cell.layer, ty, tx);
			cellSlots.push({ slot, id: group.spriteIndex[slot] ?? 0 });
		}
	}
	const cellW = group.width * 32;
	const cellH = group.height * 32;
	const sheetW = group.patternX * group.layers * cellW;
	const sheetH = group.patternY * group.frames * group.patternZ * cellH;

	const stepper = (label: string, value: number, count: number, set: (v: number) => void) =>
		count > 1 ? (
			<label className="ss-edit-stepper" title={`${label}: 0–${count - 1}`}>
				<span>{label}</span>
				<NumField value={value} min={0} max={count - 1} onCommit={set} width={44} />
				<span className="ss-edit-muted">/ {count - 1}</span>
			</label>
		) : null;

	return (
		<div className="ss-editor">
			<Section
				title="Geometry"
				subtitle={`${group.width}×${group.height} · ${group.layers}L · ${group.patternX}×${group.patternY}×${group.patternZ} · ${group.frames}f`}
				open={open.geometry}
				onToggle={() => toggle('geometry')}
			>
				{detail.groups.length > 1 && (
					<label className="ss-edit-row">
						<span>Frame group</span>
						<select className="ss-edit-input" value={groupIdx} onChange={e => setGroupIdx(Number(e.target.value))}>
							{detail.groups.map((g, i) => (
								<option key={i} value={i}>
									{i}: {g.groupType === 1 ? 'moving' : 'idle'} ({g.width}×{g.height}, {g.frames}f)
								</option>
							))}
						</select>
					</label>
				)}
				<div className="ss-edit-grid2">
					<label className="ss-edit-row">
						<span>Width (tiles)</span>
						<NumField value={group.width} min={1} max={8} onCommit={v => setGeometry({ width: v })} />
					</label>
					<label className="ss-edit-row">
						<span>Height (tiles)</span>
						<NumField value={group.height} min={1} max={8} onCommit={v => setGeometry({ height: v })} />
					</label>
					<label className="ss-edit-row" title="Real drawn size in px; only stored for things larger than 1×1">
						<span>Exact size</span>
						<NumField
							value={group.exactSize}
							min={1}
							max={255}
							disabled={group.width === 1 && group.height === 1}
							onCommit={v => setGeometry({ exactSize: v })}
						/>
					</label>
					<label className="ss-edit-row">
						<span>Layers</span>
						<NumField value={group.layers} min={1} max={8} onCommit={v => setGeometry({ layers: v })} />
					</label>
					<label className="ss-edit-row">
						<span>Pattern X</span>
						<NumField value={group.patternX} min={1} max={64} onCommit={v => setGeometry({ patternX: v })} />
					</label>
					<label className="ss-edit-row">
						<span>Pattern Y</span>
						<NumField value={group.patternY} min={1} max={64} onCommit={v => setGeometry({ patternY: v })} />
					</label>
					<label className="ss-edit-row" title={cfg.version <= 750 ? 'Clients up to 7.50 store no Z pattern' : undefined}>
						<span>Pattern Z</span>
						<NumField
							value={group.patternZ}
							min={1}
							max={64}
							disabled={cfg.version <= 750}
							onCommit={v => setGeometry({ patternZ: v })}
						/>
					</label>
					<label className="ss-edit-row">
						<span>Frames</span>
						<NumField value={group.frames} min={1} max={255} onCommit={v => setGeometry({ frames: v })} />
					</label>
				</div>
				<div className="ss-edit-muted">
					{groupBlock(group) * group.frames} sprite slots · sheet {sheetW}×{sheetH} px
				</div>
			</Section>

			{group.frames > 1 && (
				<Section title="Animation" subtitle={`${group.frames} frames`} open={open.animation} onToggle={() => toggle('animation')}>
					{cfg.frameDurations ? (
						<>
							<div className="ss-edit-grid2">
								<label className="ss-edit-row">
									<span>Mode</span>
									<select
										className="ss-edit-input"
										value={group.animation?.mode ?? 0}
										onChange={e => setAnimation({ mode: Number(e.target.value) })}
									>
										<option value={0}>Asynchronous</option>
										<option value={1}>Synchronous</option>
									</select>
								</label>
								<label className="ss-edit-row" title="0 = infinite, >0 = repeat count, <0 = ping-pong">
									<span>Loop count</span>
									<NumField
										value={group.animation?.loopCount ?? 0}
										min={-2147483648}
										max={2147483647}
										onCommit={v => setAnimation({ loopCount: v })}
									/>
								</label>
								<label className="ss-edit-row" title="-1 = random start frame">
									<span>Start frame</span>
									<NumField
										value={group.animation?.startFrame ?? 0}
										min={-1}
										max={group.frames - 1}
										onCommit={v => setAnimation({ startFrame: v })}
									/>
								</label>
							</div>
							<table className="ss-edit-table">
								<thead>
									<tr>
										<th>Frame</th>
										<th>Min ms</th>
										<th>Max ms</th>
									</tr>
								</thead>
								<tbody>
									{Array.from({ length: group.frames }, (_, f) => {
										const d = group.animation?.durations[f] ?? [500, 500];
										const setDur = (i: 0 | 1, v: number) => {
											const durations = (group.animation?.durations ?? []).slice(0, group.frames);
											while (durations.length < group.frames) durations.push([500, 500]);
											const pair: [number, number] = [durations[f][0], durations[f][1]];
											pair[i] = v;
											durations[f] = pair;
											setAnimation({ durations });
										};
										return (
											<tr key={f} className={f === localFrame ? 'ss-edit-row-current' : undefined}>
												<td className="mono">{f}</td>
												<td>
													<NumField value={d[0]} min={0} max={4294967295} onCommit={v => setDur(0, v)} width={80} />
												</td>
												<td>
													<NumField value={d[1]} min={0} max={4294967295} onCommit={v => setDur(1, v)} width={80} />
												</td>
											</tr>
										);
									})}
								</tbody>
							</table>
						</>
					) : (
						<div className="ss-edit-muted">
							This client version (v{(cfg.version / 100).toFixed(2)}) stores no per-frame durations; frames play at
							the client's fixed rate.
						</div>
					)}
				</Section>
			)}

			<Section
				title="Sprites"
				subtitle={`cell ${cellW}×${cellH} px`}
				open={open.sprites}
				onToggle={() => toggle('sprites')}
			>
				<div className="ss-edit-steppers">
					{stepper('Frame', cell.frame, detail.frames, v => onCellChange({ ...cell, frame: v }))}
					{stepper('X', cell.dir, group.patternX, v => onCellChange({ ...cell, dir: v }))}
					{stepper('Y', cell.diry, group.patternY, v => onCellChange({ ...cell, diry: v }))}
					{stepper('Z', cell.patz, group.patternZ, v => onCellChange({ ...cell, patz: v }))}
					{stepper('Layer', cell.layer, group.layers, v => onCellChange({ ...cell, layer: v }))}
				</div>
				<div
					className="ss-slot-grid"
					style={{ gridTemplateColumns: `repeat(${group.width}, ${SLOT_PX + 4}px)` }}
				>
					{cellSlots.map(({ slot, id }) => (
						<div
							key={slot}
							className={`ss-slot${dropSlot === slot ? ' ss-slot-drop' : ''}`}
							data-slot={slot}
							title={`slot ${slot} — drop a 32×32 PNG here to replace just this sprite`}
						>
							<div className="ss-slot-img" style={{ width: SLOT_PX, height: SLOT_PX }}>
								{id !== 0 && (
									<img src={spriteUrl(spr, id, transparent)} width={SLOT_PX} height={SLOT_PX} draggable={false} alt="" />
								)}
							</div>
							<NumField value={id} min={0} max={spr.spriteCount} onCommit={v => setSlotId(slot, v)} width={SLOT_PX + 4} />
						</div>
					))}
				</div>
				<div className="ss-edit-muted">
					Drop a {cellW}×{cellH} PNG on the preview to replace this cell, a {sheetW}×{sheetH} PNG to replace the whole
					sheet, or another 32-px multiple to resize the {category} to that footprint. Sprites shared with other
					things are copied to new ids.
				</div>
			</Section>

			<Section
				title="Flags"
				subtitle={`${detail.attrs.length} set`}
				open={open.flags}
				onToggle={() => toggle('flags')}
			>
				<div className="ss-flag-list">
					{sortedSpecs.map(spec => {
						const attr = detail.attrs.find(a => a.id === spec.id);
						const label = spec.name || `flag 0x${spec.id.toString(16).toUpperCase().padStart(2, '0')}`;
						return (
							<div key={spec.id} className={`ss-flag-row${attr ? ' ss-flag-row-on' : ''}`}>
								<label className="ss-flag-toggle" title={`0x${spec.id.toString(16).toUpperCase().padStart(2, '0')} · ${KIND_LABEL[spec.kind] || 'no value'}`}>
									<input type="checkbox" checked={!!attr} onChange={e => toggleFlag(spec, e.target.checked)} />
									<span>{label}</span>
								</label>
								{attr && <AttrValueEditor attr={attr} onChange={patch => setAttrValue(attr.id, patch)} />}
							</div>
						);
					})}
					{unknownAttrs.map(attr => (
						<div key={`u${attr.id}`} className="ss-flag-row ss-flag-row-on">
							<label className="ss-flag-toggle" title="Not in this version's catalog; kept verbatim">
								<input
									type="checkbox"
									checked
									onChange={() => void commitThing(detail.attrs.filter(a => a.id !== attr.id), detail.groups)}
								/>
								<span>{attr.name || `attr ${attr.id}`}</span>
							</label>
							<AttrValueEditor attr={attr} onChange={patch => setAttrValue(attr.id, patch)} />
						</div>
					))}
				</div>
			</Section>

			{isItem && (
				<Section
					title="Server item (items.otb)"
					subtitle={otb ? (serverItems.length ? serverItems.map(i => `#${i.serverId}`).join(', ') : 'unmapped') : 'no items.otb'}
					open={open.otb}
					onToggle={() => toggle('otb')}
				>
					{!otb ? (
						<div className="ss-edit-muted">No items.otb was found next to the client files.</div>
					) : otbError ? (
						<div className="ss-edit-muted">{otbError}</div>
					) : (
						<>
							{serverItems.map(item => (
								<OtbItemEditor
									key={item.index}
									item={item}
									detail={detail}
									onCommit={edit => void commitOtb(item, edit)}
									onAttrs={attrs => void otbEditAttrs(item, attrs)}
								/>
							))}
							<button
								className="ss-btn ss-edit-add"
								onClick={async () => {
									try {
										const added = await addOtbItem(otb.path, detail.id);
										setServerItems(list => [...list, added]);
										onServerEdited();
										showToast('ok', `Added server item ${added.serverId} → client ${detail.id}`);
									} catch (e) {
										showToast('error', String(e));
									}
								}}
							>
								<Plus size={14} />
								{serverItems.length ? 'Add another server item' : 'Add server item for this client id'}
							</button>
						</>
					)}
				</Section>
			)}

			{isItem && (
				<Section
					title="items.xml"
					subtitle={xml ? `${Object.values(xmlItems).reduce((n, l) => n + l.length, 0)} entries` : 'no items.xml'}
					open={open.xml}
					onToggle={() => toggle('xml')}
				>
					{!xml ? (
						<div className="ss-edit-muted">No items.xml was found next to the client files.</div>
					) : serverItems.length === 0 ? (
						<div className="ss-edit-muted">Map a server item first; items.xml entries are keyed by server id.</div>
					) : (
						serverItems.map(item => {
							const entries = xmlItems[item.serverId] ?? [];
							return (
								<div key={item.index} className="ss-xml-block">
									<div className="ss-edit-subhead">server id {item.serverId}</div>
									{entries.map(entry => (
										<XmlItemEditor
											key={entry.index}
											entry={entry}
											onCommit={el => void commitXml(item.serverId, entry, el)}
										/>
									))}
									{entries.length === 0 && (
										<button
											className="ss-btn ss-edit-add"
											onClick={async () => {
												try {
													const name =
														item.attrs.find(a => a.attr === 0x12)?.text ?? detail.name ?? `item ${item.serverId}`;
													const added = await addXmlItem(xml.path, item.serverId, name);
													setXmlItems(m => ({ ...m, [item.serverId]: [added] }));
													onServerEdited();
												} catch (e) {
													showToast('error', String(e));
												}
											}}
										>
											<Plus size={14} />
											Add items.xml entry for {item.serverId}
										</button>
									)}
								</div>
							);
						})
					)}
				</Section>
			)}
		</div>
	);
}

// ---------- Attribute value editors ----------

function AttrValueEditor({ attr, onChange }: { attr: ThingAttr; onChange: (patch: Partial<ThingAttr>) => void }) {
	switch (attr.kind) {
		case 'none':
			return null;
		case 'u16':
			return (
				<div className="ss-flag-value">
					<NumField value={attr.num ?? 0} min={0} max={65535} onCommit={v => onChange({ num: v })} width={72} />
				</div>
			);
		case 'u16x2': {
			const [a, b] = attr.pair ?? [0, 0];
			const labels = attr.name === 'light' ? ['level', 'color'] : attr.name === 'offset' ? ['x', 'y'] : ['a', 'b'];
			return (
				<div className="ss-flag-value">
					<span className="ss-edit-muted">{labels[0]}</span>
					<NumField value={a} min={-32768} max={65535} onCommit={v => onChange({ pair: [v, b] })} width={64} />
					<span className="ss-edit-muted">{labels[1]}</span>
					<NumField value={b} min={-32768} max={65535} onCommit={v => onChange({ pair: [a, v] })} width={64} />
				</div>
			);
		}
		case 'str':
			return (
				<div className="ss-flag-value ss-flag-value-wide">
					<TextField value={attr.text ?? ''} onCommit={v => onChange({ text: v })} />
				</div>
			);
		case 'market': {
			const m = attr.market ?? { category: 0, tradeAs: 0, showAs: 0, name: '', profession: 0, level: 0 };
			const set = (patch: Partial<typeof m>) => onChange({ market: { ...m, ...patch } });
			return (
				<div className="ss-flag-value ss-flag-value-block">
					<label>
						<span>name</span>
						<TextField value={m.name} onCommit={v => set({ name: v })} />
					</label>
					<label>
						<span>category</span>
						<NumField value={m.category} min={0} max={65535} onCommit={v => set({ category: v })} width={64} />
					</label>
					<label>
						<span>trade as</span>
						<NumField value={m.tradeAs} min={0} max={65535} onCommit={v => set({ tradeAs: v })} width={64} />
					</label>
					<label>
						<span>show as</span>
						<NumField value={m.showAs} min={0} max={65535} onCommit={v => set({ showAs: v })} width={64} />
					</label>
					<label>
						<span>profession</span>
						<NumField value={m.profession} min={0} max={65535} onCommit={v => set({ profession: v })} width={64} />
					</label>
					<label>
						<span>level</span>
						<NumField value={m.level} min={0} max={65535} onCommit={v => set({ level: v })} width={64} />
					</label>
				</div>
			);
		}
		case 'bones': {
			const bones = attr.bones ?? [
				[0, 0],
				[0, 0],
				[0, 0],
				[0, 0]
			];
			const dirs = ['N', 'E', 'S', 'W'];
			return (
				<div className="ss-flag-value ss-flag-value-block">
					{bones.map(([x, y], i) => (
						<label key={i}>
							<span>{dirs[i] ?? i}</span>
							<NumField
								value={x}
								min={-32768}
								max={32767}
								width={56}
								onCommit={v => {
									const next = bones.map(p => [p[0], p[1]] as [number, number]);
									next[i][0] = v;
									onChange({ bones: next });
								}}
							/>
							<NumField
								value={y}
								min={-32768}
								max={32767}
								width={56}
								onCommit={v => {
									const next = bones.map(p => [p[0], p[1]] as [number, number]);
									next[i][1] = v;
									onChange({ bones: next });
								}}
							/>
						</label>
					))}
				</div>
			);
		}
		case 'raw':
			return <div className="ss-flag-value ss-edit-muted">{attr.raw?.length ?? 0} bytes (kept verbatim)</div>;
	}
}

// ---------- OTB item editor ----------

function OtbItemEditor({
	item,
	detail,
	onCommit,
	onAttrs
}: {
	item: OtbItem;
	detail: ThingDetail;
	onCommit: (edit: { group: number; flags: number; attrs: OtbAttr[] }) => void;
	onAttrs: (attrs: OtbAttr[]) => void;
}) {
	const [addAttr, setAddAttr] = useState('');
	const setAttr = (attr: number, patch: Partial<OtbAttr>) =>
		onAttrs(item.attrs.map(a => (a.attr === attr ? { ...a, ...patch } : a)));
	const removeAttr = (attr: number) => onAttrs(item.attrs.filter(a => a.attr !== attr));
	const addable = OTB_ADDABLE.filter(([id]) => !item.attrs.some(a => a.attr === id));
	const idAttr = (attr: number) => item.attrs.find(a => a.attr === attr);

	return (
		<div className="ss-otb-item">
			<div className="ss-edit-grid2">
				<label className="ss-edit-row" title="Server-side item id (attribute 0x10)">
					<span>Server id</span>
					<NumField
						value={idAttr(0x10)?.num ?? item.serverId}
						min={1}
						max={65535}
						onCommit={v =>
							idAttr(0x10)
								? setAttr(0x10, { num: v })
								: onAttrs([{ attr: 0x10, kind: 'u16', num: v, raw: [] }, ...item.attrs])
						}
					/>
				</label>
				<label className="ss-edit-row" title="Client id this server item draws as (attribute 0x11)">
					<span>Client id</span>
					<NumField
						value={idAttr(0x11)?.num ?? item.clientId}
						min={0}
						max={65535}
						onCommit={v =>
							idAttr(0x11)
								? setAttr(0x11, { num: v })
								: onAttrs([...item.attrs, { attr: 0x11, kind: 'u16', num: v, raw: [] }])
						}
					/>
				</label>
				<label className="ss-edit-row">
					<span>Group</span>
					<select
						className="ss-edit-input"
						value={item.group}
						onChange={e => onCommit({ group: Number(e.target.value), flags: item.flags, attrs: item.attrs })}
					>
						{OTB_GROUPS.map((g, i) => (
							<option key={i} value={i}>
								{i} – {g}
							</option>
						))}
						{item.group >= OTB_GROUPS.length && <option value={item.group}>{item.group} – unknown</option>}
					</select>
				</label>
				<label className="ss-edit-row" title="Raw flags word">
					<span>Flags</span>
					<TextField
						mono
						value={`0x${item.flags.toString(16).toUpperCase().padStart(8, '0')}`}
						onCommit={v => {
							const n = Number(v);
							if (Number.isFinite(n) && n >= 0) onCommit({ group: item.group, flags: n >>> 0, attrs: item.attrs });
						}}
					/>
				</label>
			</div>
			<div className="ss-flag-list ss-flag-list-compact">
				{OTB_FLAGS.map(([bit, name]) => (
					<label key={bit} className="ss-flag-toggle" title={`bit ${bit}`}>
						<input
							type="checkbox"
							checked={(item.flags & (1 << bit)) !== 0}
							onChange={e =>
								onCommit({
									group: item.group,
									flags: e.target.checked ? item.flags | (1 << bit) : item.flags & ~(1 << bit),
									attrs: item.attrs
								})
							}
						/>
						<span>{name}</span>
					</label>
				))}
			</div>
			<div className="ss-kv-list">
				{item.attrs
					.filter(a => a.attr !== 0x10 && a.attr !== 0x11)
					.map(a => (
						<div key={a.attr} className="ss-kv-row">
							<span className="ss-kv-key" title={`0x${a.attr.toString(16).toUpperCase().padStart(2, '0')}`}>
								{otbAttrName(a.attr)}
							</span>
							{a.kind === 'u8' || a.kind === 'u16' ? (
								<NumField
									value={a.num ?? 0}
									min={0}
									max={a.kind === 'u8' ? 255 : 65535}
									onCommit={v => setAttr(a.attr, { num: v })}
									width={80}
								/>
							) : a.kind === 'str' ? (
								<TextField value={a.text ?? ''} onCommit={v => setAttr(a.attr, { text: v })} />
							) : a.kind === 'light' ? (
								<span className="ss-kv-pair">
									<NumField value={a.pair?.[0] ?? 0} min={0} max={65535} onCommit={v => setAttr(a.attr, { pair: [v, a.pair?.[1] ?? 0] })} width={64} />
									<NumField value={a.pair?.[1] ?? 0} min={0} max={65535} onCommit={v => setAttr(a.attr, { pair: [a.pair?.[0] ?? 0, v] })} width={64} />
								</span>
							) : (
								<span className="ss-kv-raw mono" title="Opaque payload, kept verbatim">
									{hex(a.raw).slice(0, 32)}
									{a.raw.length > 16 ? '…' : ''} ({a.raw.length} B)
								</span>
							)}
							<button className="ss-kv-remove" title="Remove attribute" onClick={() => removeAttr(a.attr)}>
								<Trash2 size={13} />
							</button>
						</div>
					))}
			</div>
			<div className="ss-edit-actions">
				<select
					className="ss-edit-input"
					value={addAttr}
					onChange={e => {
						const id = Number(e.target.value);
						const kind = OTB_ADDABLE.find(([a]) => a === id)?.[1];
						if (!kind) return;
						const a: OtbAttr = { attr: id, kind, raw: [] };
						if (kind === 'str') a.text = '';
						else if (kind === 'light') a.pair = [0, 0];
						else a.num = 0;
						onAttrs([...item.attrs, a]);
						setAddAttr('');
					}}
				>
					<option value="">Add attribute…</option>
					{addable.map(([id]) => (
						<option key={id} value={id}>
							{otbAttrName(id)}
						</option>
					))}
				</select>
				<button
					className="ss-btn"
					title="Derive group, flags, speed, light, minimap color and stack order from the client's .dat flags"
					onClick={() => onCommit(syncOtbFromDat(item, detail))}
				>
					<Copy size={14} />
					Copy client flags
				</button>
			</div>
		</div>
	);
}

// ---------- items.xml entry editor ----------

function XmlItemEditor({ entry, onCommit }: { entry: XmlItem; onCommit: (element: XmlElement) => void }) {
	const el = entry.element;
	const setAttrs = (attrs: [string, string][]) => onCommit({ ...el, attrs });
	const setChildren = (children: XmlChild[]) => onCommit({ ...el, children });
	const range = entry.fromId !== undefined && entry.toId !== undefined;

	return (
		<div className="ss-xml-item">
			{range && (
				<div className="ss-edit-muted">
					This entry covers ids {entry.fromId}–{entry.toId}; edits apply to the whole range.
				</div>
			)}
			<div className="ss-kv-list">
				{el.attrs.map(([k, v], i) => (
					<div key={`${i}-${k}`} className="ss-kv-row">
						<TextField
							value={k}
							mono
							onCommit={nk => {
								const attrs = el.attrs.map(p => [p[0], p[1]] as [string, string]);
								attrs[i][0] = nk;
								setAttrs(attrs);
							}}
						/>
						<TextField
							value={v}
							onCommit={nv => {
								const attrs = el.attrs.map(p => [p[0], p[1]] as [string, string]);
								attrs[i][1] = nv;
								setAttrs(attrs);
							}}
						/>
						<button
							className="ss-kv-remove"
							title="Remove"
							disabled={k === 'id' || k === 'fromid' || k === 'toid'}
							onClick={() => setAttrs(el.attrs.filter((_, j) => j !== i))}
						>
							<Trash2 size={13} />
						</button>
					</div>
				))}
			</div>
			<div className="ss-edit-actions">
				{['name', 'article', 'plural', 'editorsuffix']
					.filter(k => !el.attrs.some(([ek]) => ek === k))
					.map(k => (
						<button key={k} className="ss-btn ss-btn-small" onClick={() => setAttrs([...el.attrs, [k, '']])}>
							<Plus size={12} />
							{k}
						</button>
					))}
				<button className="ss-btn ss-btn-small" onClick={() => setAttrs([...el.attrs, ['', '']])}>
					<Plus size={12} />
					other
				</button>
			</div>
			<div className="ss-edit-subhead">attributes</div>
			<XmlChildrenEditor children={el.children} onChange={setChildren} />
		</div>
	);
}

function XmlChildrenEditor({ children, onChange }: { children: XmlChild[]; onChange: (children: XmlChild[]) => void }) {
	const update = (i: number, child: XmlChild) => {
		const next = children.slice();
		next[i] = child;
		onChange(next);
	};
	return (
		<div className="ss-xml-children">
			{children.map((child, i) =>
				child.kind === 'element' ? (
					<div key={i} className="ss-xml-child">
						<div className="ss-kv-row">
							<span className="ss-kv-key mono">{child.name}</span>
							{child.attrs.map(([k, v], j) => (
								<span key={j} className="ss-kv-pair">
									<TextField
										value={k}
										mono
										onCommit={nk => {
											const attrs = child.attrs.map(p => [p[0], p[1]] as [string, string]);
											attrs[j][0] = nk;
											update(i, { ...child, attrs });
										}}
									/>
									<TextField
										value={v}
										onCommit={nv => {
											const attrs = child.attrs.map(p => [p[0], p[1]] as [string, string]);
											attrs[j][1] = nv;
											update(i, { ...child, attrs });
										}}
									/>
								</span>
							))}
							<button
								className="ss-kv-remove"
								title="Add an attribute to this element"
								onClick={() => update(i, { ...child, attrs: [...child.attrs, ['', '']] })}
							>
								<Plus size={13} />
							</button>
							<button className="ss-kv-remove" title="Remove" onClick={() => onChange(children.filter((_, j) => j !== i))}>
								<Trash2 size={13} />
							</button>
						</div>
						{child.children.length > 0 && (
							<div className="ss-xml-nested">
								<XmlChildrenEditor children={child.children} onChange={c => update(i, { ...child, children: c })} />
							</div>
						)}
					</div>
				) : (
					<div key={i} className="ss-kv-row ss-edit-muted">
						<span className="mono">{child.kind === 'comment' ? '<!-- -->' : 'text'}</span>
						<span className="ss-xml-text">{child.text}</span>
						<button className="ss-kv-remove" title="Remove" onClick={() => onChange(children.filter((_, j) => j !== i))}>
							<Trash2 size={13} />
						</button>
					</div>
				)
			)}
			<button
				className="ss-btn ss-btn-small"
				onClick={() =>
					onChange([
						...children,
						{ kind: 'element', name: 'attribute', attrs: [['key', ''], ['value', '']], children: [] }
					])
				}
			>
				<Plus size={12} />
				attribute
			</button>
		</div>
	);
}
