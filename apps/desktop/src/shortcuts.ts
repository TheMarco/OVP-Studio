// Portable shortcuts identify a command by its default key. Mac tool modes
// are retained on import, even when they are unavailable on this platform.
export const commands = {
  j:'Play backward',k:'Stop',l:'Play forward',i:'Mark in',o:'Mark out',
  s:'Snap',b:'Split at playhead',f:'Match frame',m:'Marker',
} as const;
const known = [...Object.keys(commands),'t','v','c','y'];
export type Layout = Record<string,string>;
export const setting = 'ovp.editKeys.v1';

export function parseLayout(raw: unknown):Layout {
  if (!raw || Array.isArray(raw) || typeof raw!=='object') throw Error('Choose an OVP keyboard preset.');
  const map:Layout={};
  for(const [key,value] of Object.entries(raw)) {
    if(!known.includes(key)||typeof value!=='string'||!/^[a-z]$/.test(value))throw Error('Use one letter per shortcut.');
    map[key]=value;
  }
  const used=new Set<string>();
  for(const key of known) {
    const letter=map[key]??key;
    if(used.has(letter))throw Error(letter.toUpperCase()+' is assigned twice. Choose another key.');
    used.add(letter);
  }
  return map;
}
export function readLayout():Layout {
  try {return parseLayout(JSON.parse(localStorage.getItem(setting)??'{}'))}catch{return {}}
}
export function commandFor(key:string,layout=readLayout()){
  if(!/^[A-Za-z]$/.test(key))return key;
  const letter=key.toLowerCase();
  return known.find(action=>(layout[action]??action)===letter)??'';
}
