import type { PluginManifest } from '../../plugin-sdk';
import type { OpenPlugin } from './open-queue';
import type { PluginEvent } from './diagnostics';
import { isTauri } from '../lib/tauri';
import { invokeWithDialog } from '../lib/desktop-dialog';
import { readZip } from './drop';

interface ProjectLink { agent: string; chat: string; recent: string }

export interface InstalledPackage {
  reviewed?: boolean;
  grants?: string[];
  adapted?: boolean;
  events?: PluginEvent[];
  signer?: string | null;
  bytes: number;
  source: 'project' | 'official' | 'bundled' | 'zip' | 'unknown';
  origin: ProjectLink | null;
  failures: number;
  exits: number;
  enabled: boolean;
  runnable: boolean;
  restriction?: string | null;
  manifest: PluginManifest;
  revision: string;
  digest: string;
  previous: string | null;
}

export interface RetainedData {
  storageVersion?: number;
  occupied: boolean;
  token: string;
  id: string;
  name: string;
  source: InstalledPackage['source'];
  bytes: number;
  saved: number;
  digest: string | null;
  revision: string | null;
}

export interface MarketEntry {
  manifest: PluginManifest;
  status: 'install' | 'update' | 'installed' | 'conflict' | 'incompatible';
}

export interface OnlineMarket {
  signer?: string | null;
  primaryKey?: string | null;
  sequence: number;
  issuedAt: number;
  expiresAt: number;
  expired: boolean;
  error: string | null;
  entries: (MarketEntry & { changes: string; size: number })[];
}

export type PackageAction = OpenPlugin | { kind: 'list' | 'import' | 'refreshMarket' | 'cleanLegacy' } |
  { kind: 'importZip'; file: File } |
  { kind: 'discardData'; token: string } |
  { kind: 'restoreData'; token: string; id: string; revision: string } |
  { kind: 'installProject' | 'exportProject' | 'previewProject'; snapshot: { project: string; draft: string; digest: string; origin?: ProjectLink } } |
  { kind: 'installMarket'; id: string; version: string; sequence: number } |
  { kind: 'installSample' | 'previewSample'; id: string; version: string } |
  { kind: 'sync'; paused: boolean } |
  { kind: 'enable'; id: string; revision: string } |
  { kind: 'setGrant'; id: string; revision: string; keys: string[]; allow: boolean } |
  { kind: 'showFolder' | 'export' | 'rollback' | 'remove' | 'disable' | 'revokeGrants' | 'previewInstalled' | 'clearData' | 'exportDiagnostics' | 'clearDiagnostics'; id: string; revision: string };

export type DesktopAction = Exclude<PackageAction, { kind: 'enable' }> |
  (Extract<PackageAction, { kind: 'enable' }> & { digest: string; review: boolean });

export type PreviewResult = 'ready' | 'cancelled' | 'unavailable' | 'failed' | 'timedOut' | 'empty' | 'startupError';

export interface PackageResponse {
  preview?: PreviewResult;
  workspace: boolean;
  retained: RetainedData[];
  legacyBytes: number;
  online: OnlineMarket | null;
  market: MarketEntry[];
  packages: InstalledPackage[];
  message: string | null;
}

type Placement = { kind: 'close' | 'detach' } | { kind: 'frame'; sequence: number; rect: number[] } | { kind: 'command'; id: string };

export async function placePlugin(ticket: string, placement: Placement): Promise<void> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('plugin_workspace', { ticket, placement });
}

export function supportsPackages(): boolean {
  return isTauri() && /^(Mac|Win)/.test(navigator.platform);
}

export async function cancelPluginOpen(ticket: string): Promise<void> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('cancel_plugin_open', { ticket });
}

function workspaceViewport() {
  const body = document.querySelector('.body');
  const rail = body?.querySelector(':scope > .rail');
  if (!body || !rail) return undefined;
  const bounds = body.getBoundingClientRect();
  return [Math.round(bounds.right - rail.getBoundingClientRect().right), Math.round(bounds.height)];
}

export async function desktopPackages(action: DesktopAction, agent: string, ticket?: string, dark?: boolean): Promise<PackageResponse> {
  const request = action.kind === 'importZip' ? { kind: action.kind, archive: await readZip(action.file) }
    : action.kind === 'open' ? { kind: action.kind, id: action.id, revision: action.revision, ticket, viewport: workspaceViewport() } : action;
  return invokeWithDialog<PackageResponse>('desktop_packages', { action: request, agent, dark });
}
