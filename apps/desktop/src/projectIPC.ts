import { invoke } from '@tauri-apps/api/core';
import { createContext, useContext } from 'react';

// Bind commands to the activation that created the editor. Never read a global
// current ID after awaiting a file picker, a media request, or a shader preview.
export function projectInvoke(projectSession?: number): typeof invoke {
  if (projectSession === undefined) return invoke;
  return (command, args, options) => invoke(command, { ...args, projectSession }, options);
}

export const ProjectIPC = createContext<typeof invoke>(invoke);
export function useProjectInvoke() {
  return useContext(ProjectIPC);
}
