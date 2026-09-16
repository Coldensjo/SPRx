import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

export default defineConfig({
	plugins: [react()],
	server: {
		port: 8090,
		strictPort: true,
		// Keep Vite's file watcher out of the Rust build tree: cargo locks
		// artifacts there, which crashes the watcher with EBUSY on Windows.
		watch: {
			ignored: ['**/src-tauri/**']
		}
	},
	clearScreen: false,
	build: {
		outDir: 'dist',
		target: 'chrome110'
	}
});
