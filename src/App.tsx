import { useCallback, useEffect, useRef, useState } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { ask, open as openDialog } from '@tauri-apps/plugin-dialog';
import {
	AlertCircle,
	CheckCircle2,
	FolderOpen,
	Grid3X3,
	Minus,
	PersonStanding,
	Package,
	Save,
	SlidersHorizontal,
	Sparkles,
	Square,
	Wand2,
	X
} from 'lucide-react';
import {
	closeDat,
	closeItemsXml,
	closeOtb,
	closeSpr,
	DirtyState,
	getDirty,
	openDat,
	OpenDat,
	openItemsXml,
	openOtb,
	openSpr,
	OpenFile,
	OtbInfo,
	probePair,
	saveChanged,
	ThingCategory,
	XmlInfo
} from './spr';
import { ExportSettings, loadExportSettings, saveExportSettings } from './settings';
import Landing from './Landing';
import Viewer from './Viewer';
import ThingsView from './ThingsView';
import ExportSettingsDialog from './ExportSettingsDialog';

const RECENT_KEY = 'sprx.recent';
const MAX_RECENT = 8;
const IMAGE_RE = /\.(png|gif)$/i;
const NO_DIRTY: DirtyState = { dat: false, spr: false, otb: false, xml: false };

export interface Toast {
	kind: 'ok' | 'error';
	msg: string;
}

export interface FileSet {
	spr: OpenFile;
	dat: OpenDat | null;
	datError: string | null;
	transparent: boolean;
	/** Server item table found next to the client files, when present. */
	otb: OtbInfo | null;
	/** Server item definitions found next to the client files, when present. */
	xml: XmlInfo | null;
}

/**
 * Handlers a view registers to receive OS image-file drags. Coordinates are
 * logical CSS pixels relative to the viewport (usable with elementFromPoint).
 */
export interface ImageDropHandlers {
	hover: (x: number, y: number) => void;
	leave: () => void;
	drop: (paths: string[], x: number, y: number) => Promise<boolean>;
}

type Tab = ThingCategory | 'sprites';

function fileNames(paths: string[]): string {
	return paths.map(p => p.split(/[\\/]/).pop() ?? p).join(', ');
}

function loadRecent(): string[] {
	try {
		const raw = localStorage.getItem(RECENT_KEY);
		const list = raw ? JSON.parse(raw) : [];
		return Array.isArray(list) ? list.filter(p => typeof p === 'string') : [];
	} catch {
		return [];
	}
}

function fileName(path: string): string {
	return path.split(/[\\/]/).pop() ?? path;
}

export default function App() {
	const [files, setFiles] = useState<FileSet | null>(null);
	const [tab, setTab] = useState<Tab>('item');
	const [thingSel, setThingSel] = useState<Partial<Record<ThingCategory, number>>>({});
	const [error, setError] = useState<string | null>(null);
	const [opening, setOpening] = useState(false);
	const [dropActive, setDropActive] = useState(false);
	const [recent, setRecent] = useState<string[]>(loadRecent);
	const [toast, setToast] = useState<Toast | null>(null);
	const [exportSettings, setExportSettings] = useState<ExportSettings>(loadExportSettings);
	const [showExportSettings, setShowExportSettings] = useState(false);
	const [dirty, setDirty] = useState<DirtyState>(NO_DIRTY);
	const [saving, setSaving] = useState(false);
	// The things view registers here to receive OS image drops (sprite replacement).
	const imageDropRef = useRef<ImageDropHandlers | null>(null);
	// Whether the drag currently over the window carries image files.
	const imageDragRef = useRef(false);

	const applyExportSettings = useCallback((settings: ExportSettings) => {
		setExportSettings(settings);
		saveExportSettings(settings);
	}, []);

	const showToast = useCallback((kind: Toast['kind'], msg: string) => {
		setToast({ kind, msg });
	}, []);

	useEffect(() => {
		if (!toast) return;
		const t = setTimeout(() => setToast(null), 3500);
		return () => clearTimeout(t);
	}, [toast]);

	const anyDirty = dirty.dat || dirty.spr || dirty.otb || dirty.xml;

	/** Re-reads which open files have unsaved edits. */
	const refreshDirty = useCallback(async (set: FileSet | null) => {
		if (!set) {
			setDirty(NO_DIRTY);
			return;
		}
		try {
			setDirty(
				await getDirty({
					sprPath: set.spr.path,
					datPath: set.dat?.path,
					otbPath: set.otb?.path,
					xmlPath: set.xml?.path
				})
			);
		} catch {
			/* stale paths while switching files */
		}
	}, []);

	/**
	 * After an in-memory edit: bust the protocol image caches (sprites and thing
	 * previews are keyed by these versions) and refresh the dirty indicators.
	 * `spriteCount` updates the raw sprite tab when sprites were allocated.
	 */
	const onEdited = useCallback(
		(spriteCount?: number) => {
			setFiles(f => {
				if (!f) return f;
				const now = Date.now();
				const next: FileSet = {
					...f,
					spr: { ...f.spr, version: now, spriteCount: spriteCount ?? f.spr.spriteCount },
					dat: f.dat ? { ...f.dat, cacheKey: now } : null
				};
				void refreshDirty(next);
				return next;
			});
		},
		[refreshDirty]
	);

	const closeAll = useCallback(async (set: FileSet) => {
		await closeSpr(set.spr.path).catch(() => {});
		if (set.dat) await closeDat(set.dat.path).catch(() => {});
		if (set.otb) await closeOtb(set.otb.path).catch(() => {});
		if (set.xml) await closeItemsXml(set.xml.path).catch(() => {});
	}, []);

	/** Asks before discarding unsaved edits; resolves true when it is fine to proceed. */
	const confirmDiscard = useCallback(async () => {
		if (!anyDirty) return true;
		const changed = [dirty.spr && '.spr', dirty.dat && '.dat', dirty.otb && '.otb', dirty.xml && 'items.xml']
			.filter(Boolean)
			.join(', ');
		return ask(`Unsaved changes in ${changed} will be lost. Continue without saving?`, {
			title: 'Discard changes?',
			kind: 'warning',
			okLabel: 'Discard',
			cancelLabel: 'Cancel'
		});
	}, [anyDirty, dirty]);

	const openFile = useCallback(
		async (path: string) => {
			if (!(await confirmDiscard())) return;
			setOpening(true);
			setError(null);
			try {
				const pair = await probePair(path);
				if (!pair.spr) {
					throw new Error(`No .spr file found next to ${fileName(path)}`);
				}
				if (files) await closeAll(files);
				const spr = await openSpr(pair.spr);
				const transparent = pair.transparency ?? spr.extended;
				let dat: OpenDat | null = null;
				let datError: string | null = null;
				if (pair.dat) {
					try {
						dat = await openDat(pair.dat);
					} catch (e) {
						datError = String(e);
					}
				} else {
					datError = 'No .dat file found next to the .spr';
				}
				// Server-side item files are optional; a broken one just disables its editor section.
				let otb: OtbInfo | null = null;
				let xml: XmlInfo | null = null;
				const sideErrors: string[] = [];
				if (dat && pair.otb) {
					try {
						otb = await openOtb(pair.otb);
					} catch (e) {
						sideErrors.push(`items.otb: ${e}`);
					}
				}
				if (dat && pair.xml) {
					try {
						xml = await openItemsXml(pair.xml);
					} catch (e) {
						sideErrors.push(`items.xml: ${e}`);
					}
				}
				setFiles({ spr, dat, datError, transparent, otb, xml });
				setDirty(NO_DIRTY);
				setThingSel({});
				setTab(dat ? 'item' : 'sprites');
				if (datError) showToast('error', `${datError} — showing raw sprites only`);
				else if (sideErrors.length > 0) showToast('error', sideErrors.join(' · '));
				setRecent(prev => {
					const next = [path, ...prev.filter(p => p !== path)].slice(0, MAX_RECENT);
					localStorage.setItem(RECENT_KEY, JSON.stringify(next));
					return next;
				});
			} catch (e) {
				setError(e instanceof Error ? e.message : String(e));
			} finally {
				setOpening(false);
			}
		},
		[files, showToast, confirmDiscard, closeAll]
	);

	const pickFile = useCallback(async () => {
		const picked = await openDialog({
			multiple: false,
			filters: [{ name: 'Tibia client files', extensions: ['dat', 'spr'] }]
		});
		if (typeof picked === 'string') await openFile(picked);
	}, [openFile]);

	const closeFile = useCallback(async () => {
		if (!(await confirmDiscard())) return;
		if (files) await closeAll(files);
		setFiles(null);
		setDirty(NO_DIRTY);
		setError(null);
	}, [files, confirmDiscard, closeAll]);

	/** Writes every asset with unsaved edits (.spr, .dat, .otb, items.xml) in place. */
	const saveAll = useCallback(async () => {
		if (!files || !anyDirty || saving) return;
		setSaving(true);
		try {
			const result = await saveChanged({
				sprPath: files.spr.path,
				datPath: files.dat?.path,
				otbPath: files.otb?.path,
				xmlPath: files.xml?.path
			});
			if (result.sprInfo) {
				const info = result.sprInfo;
				setFiles(f => (f ? { ...f, spr: { ...f.spr, ...info, version: Date.now() } } : f));
			}
			await refreshDirty(files);
			showToast('ok', result.saved.length > 0 ? `Saved ${fileNames(result.saved)}` : 'Nothing to save');
		} catch (e) {
			showToast('error', `Save failed: ${e}`);
			await refreshDirty(files);
		} finally {
			setSaving(false);
		}
	}, [files, anyDirty, saving, refreshDirty, showToast]);

	useEffect(() => {
		const un = getCurrentWebview().onDragDropEvent(event => {
			const payload = event.payload;
			const scale = window.devicePixelRatio || 1;
			if (payload.type === 'enter') {
				imageDragRef.current = payload.paths.some(p => IMAGE_RE.test(p));
				if (imageDragRef.current) {
					imageDropRef.current?.hover(payload.position.x / scale, payload.position.y / scale);
				} else {
					setDropActive(true);
				}
			} else if (payload.type === 'over') {
				if (imageDragRef.current) {
					imageDropRef.current?.hover(payload.position.x / scale, payload.position.y / scale);
				} else {
					setDropActive(true);
				}
			} else if (payload.type === 'leave') {
				setDropActive(false);
				imageDropRef.current?.leave();
				imageDragRef.current = false;
			} else if (payload.type === 'drop') {
				setDropActive(false);
				imageDragRef.current = false;
				imageDropRef.current?.leave();
				const images = payload.paths.filter(p => IMAGE_RE.test(p));
				if (images.length > 0) {
					const handler = imageDropRef.current;
					if (handler) {
						void handler.drop(images, payload.position.x / scale, payload.position.y / scale).then(consumed => {
							if (!consumed) showToast('error', 'Drop the image onto a thing or the details preview to replace its sprites');
						});
					} else {
						showToast('error', 'Open a .dat/.spr pair and select a thing before dropping images');
					}
					return;
				}
				const file = payload.paths.find(p => /\.(spr|dat)$/i.test(p));
				if (file) void openFile(file);
			}
		});
		return () => {
			void un.then(f => f());
		};
	}, [openFile, showToast]);

	useEffect(() => {
		const handler = (e: KeyboardEvent) => {
			if (!(e.ctrlKey || e.metaKey)) return;
			const key = e.key.toLowerCase();
			if (key === 'o') {
				e.preventDefault();
				void pickFile();
			} else if (key === 's') {
				e.preventDefault();
				void saveAll();
			}
		};
		window.addEventListener('keydown', handler);
		return () => window.removeEventListener('keydown', handler);
	}, [pickFile, saveAll]);

	const win = getCurrentWindow();

	const closeWindow = useCallback(async () => {
		if (await confirmDiscard()) void win.close();
	}, [confirmDiscard, win]);

	const dirtyLabel = [dirty.spr && '.spr', dirty.dat && '.dat', dirty.otb && '.otb', dirty.xml && '.xml']
		.filter(Boolean)
		.join(' ');

	const navItems: { key: Tab; label: string; icon: JSX.Element; count: number | null; disabled: boolean }[] =
		files
			? [
					{
						key: 'item',
						label: 'Items',
						icon: <Package size={16} />,
						count: files.dat ? files.dat.itemLastId - files.dat.itemFirstId + 1 : null,
						disabled: !files.dat
					},
					{
						key: 'outfit',
						label: 'Outfits',
						icon: <PersonStanding size={16} />,
						count: files.dat?.outfitCount ?? null,
						disabled: !files.dat
					},
					{
						key: 'effect',
						label: 'Effects',
						icon: <Sparkles size={16} />,
						count: files.dat?.effectCount ?? null,
						disabled: !files.dat
					},
					{
						key: 'missile',
						label: 'Missiles',
						icon: <Wand2 size={16} />,
						count: files.dat?.missileCount ?? null,
						disabled: !files.dat
					},
					{
						key: 'sprites',
						label: 'Sprites',
						icon: <Grid3X3 size={16} />,
						count: files.spr.spriteCount,
						disabled: false
					}
				]
			: [];

	const openName = files
		? fileName(files.dat ? files.dat.path : files.spr.path).replace(/\.(dat|spr)$/i, '')
		: '';

	return (
		<div className="ss-app">
			<div className="ss-titlebar" data-tauri-drag-region>
				<div className="ss-titlebar-title">
					<img src="/icon.png" alt="" className="ss-titlebar-icon" width={14} height={14} />
					<span>SPRx</span>
					{files && (
						<span className="ss-titlebar-file">
							— {openName}
							{anyDirty ? ' •' : ''}
						</span>
					)}
				</div>
				<div className="ss-titlebar-spacer" data-tauri-drag-region />
				<button className="ss-caption-button" onClick={() => void win.minimize()} aria-label="Minimize">
					<Minus size={14} />
				</button>
				<button className="ss-caption-button" onClick={() => void win.toggleMaximize()} aria-label="Maximize">
					<Square size={11} />
				</button>
				<button className="ss-caption-button ss-caption-close" onClick={() => void closeWindow()} aria-label="Close">
					<X size={14} />
				</button>
			</div>

			{files ? (
				<div className="ss-body">
					<aside className="ss-sidebar">
						<div className="ss-sidebar-file" title={files.dat?.path ?? files.spr.path}>
							{openName}
						</div>
						<nav className="ss-sidebar-nav">
							{navItems.map(t => (
								<button
									key={t.key}
									className={`ss-nav-item ${tab === t.key ? 'ss-nav-item-active' : ''}`}
									disabled={t.disabled}
									onClick={() => setTab(t.key)}
								>
									{t.icon}
									<span className="ss-nav-label">{t.label}</span>
									{t.count !== null && (
										<span className="ss-nav-meta">{t.count.toLocaleString()}</span>
									)}
								</button>
							))}
						</nav>
						<div className="ss-sidebar-footer">
							<button
								className={`ss-icon-btn ss-save-btn${anyDirty ? ' ss-save-btn-dirty' : ''}`}
								onClick={() => void saveAll()}
								disabled={!anyDirty || saving}
								title={anyDirty ? `Save changed files (${dirtyLabel}) — Ctrl+S` : 'No unsaved changes'}
							>
								<Save size={14} />
								{saving ? 'Saving…' : anyDirty ? `Save ${dirtyLabel}` : 'Saved'}
							</button>
							<button className="ss-icon-btn" onClick={() => void pickFile()}>
								<FolderOpen size={14} />
								Open other
							</button>
							<button className="ss-icon-btn" onClick={() => setShowExportSettings(true)}>
								<SlidersHorizontal size={14} />
								Export settings
							</button>
							<button className="ss-icon-btn" onClick={() => void closeFile()}>
								<X size={14} />
								Close file
							</button>
						</div>
					</aside>

					<main className="ss-main">
						{tab === 'sprites' ? (
							<Viewer
								key={files.spr.path}
								file={files.spr}
								transparent={files.transparent}
								onTransparentChange={transparent =>
									setFiles(f => (f ? { ...f, transparent } : f))
								}
								exportSettings={exportSettings}
								showToast={showToast}
							/>
						) : files.dat ? (
							<ThingsView
								key={`${files.dat.path}-${tab}`}
								spr={files.spr}
								dat={files.dat}
								category={tab}
								selectedId={thingSel[tab] ?? null}
								onSelect={id => setThingSel(s => ({ ...s, [tab]: id }))}
								transparent={files.transparent}
								onTransparentChange={transparent =>
									setFiles(f => (f ? { ...f, transparent } : f))
								}
								exportSettings={exportSettings}
								showToast={showToast}
								otb={files.otb}
								xml={files.xml}
								onEdited={onEdited}
								imageDropRef={imageDropRef}
							/>
						) : null}
					</main>
				</div>
			) : (
				<Landing
					recent={recent}
					error={error}
					opening={opening}
					dropActive={dropActive}
					onPick={() => void pickFile()}
					onOpenRecent={path => void openFile(path)}
				/>
			)}

			{showExportSettings && (
				<ExportSettingsDialog
					settings={exportSettings}
					onSave={applyExportSettings}
					onClose={() => setShowExportSettings(false)}
				/>
			)}

			{toast && (
				<div className={`ss-toast ${toast.kind === 'ok' ? 'ss-toast-ok' : 'ss-toast-error'}`}>
					{toast.kind === 'ok' ? <CheckCircle2 size={15} /> : <AlertCircle size={15} />}
					<span>{toast.msg}</span>
				</div>
			)}
		</div>
	);
}
