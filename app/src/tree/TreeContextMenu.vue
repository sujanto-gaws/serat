<!--
  The tree's context menu (file-tree.md: right-click, Shift-F10, the Menu key; components.md menu
  pattern). `role="menu"` with `menuitem`s; focus moves into the menu and an item is active through
  `aria-activedescendant`. Unavailable entries are Disabled, not hidden: greyed, `aria-disabled`,
  with a tooltip saying why; they stay navigable but never activate. Trying one shows the reason in a line at
  the foot of the menu (file-tree.md, "Why a menu item is greyed"), since no tooltip appears to the keyboard.
  In a window shorter than the menu it scrolls, and an edge with more beyond it carries a chevron strip.
  Keys: Up/Down (wrapping), Home/End, Enter/Space activate, Esc closes (the host returns focus to the
  row), Tab closes. A press outside closes it.
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";

export interface MenuItem {
  id: string;
  label: string;
  enabled: boolean;
  /** Why it is unavailable (the tooltip on a disabled entry). */
  reason?: string;
  /** The accelerator as display chips for this platform ("⌘", "⇧", "N" / "Ctrl", "Shift", "N"). */
  accel?: string[];
  /** The same accelerator spoken ("Command", "Shift", "N"): what a screen reader gets instead of glyphs. */
  spoken?: string[];
}

const props = defineProps<{ items: readonly MenuItem[]; x: number; y: number; label: string }>();
const emit = defineEmits<{ select: [id: string]; close: [reason: "escape" | "tab" | "outside"] }>();

const root = ref<HTMLElement | null>(null);
const active = ref(Math.max(0, props.items.findIndex((i) => i.enabled)));

/** The greyed item that was tried; its reason is on screen until another item is moved to. */
const tried = ref<number | null>(null);
const reason = computed(() => (tried.value === null ? "" : (props.items[tried.value]?.reason ?? "")));
watch(active, () => (tried.value = null));

/** Every reason this menu can show, laid out unseen so that room for the tallest is known when it opens. */
const reasons = computed(() => [...new Set(props.items.flatMap((i) => (!i.enabled && i.reason ? [i.reason] : [])))]);

/** The second press of a double click runs nothing: what it lands on may not be what the first one did. */
function onClick(event: MouseEvent, index: number): void {
  if (event.detail <= 1) activate(index);
}

function activate(index: number): void {
  const item = props.items[index];
  if (!item) return;
  active.value = index; // a click without a move before it
  if (item.enabled) emit("select", item.id);
  else void nextTick(() => (tried.value = index)); // after the watcher above has run for the move
}

/** Whether the menu goes on past its top and bottom edges: in a window too short for all of it. */
const more = ref({ up: false, down: false });
function edges(): void {
  const box = root.value;
  if (!box) return;
  more.value = { up: box.scrollTop > 0.5, down: box.scrollHeight - box.clientHeight - box.scrollTop > 0.5 };
}
function showActive(): void {
  root.value?.querySelector(`#serat-tree-menu-${active.value}`)?.scrollIntoView?.({ block: "nearest" });
}

/** Where the menu is: at the point asked for, moved as far as it takes to stay inside the window with the
    reason line in it, so that it does not move under the pointer when the line appears. */
const at = ref({ left: props.x, top: props.y });
async function fit(): Promise<void> {
  await nextTick();
  const box = root.value;
  if (!box) return;
  // Rounded up: a fraction of a pixel short of its width, a label would wrap.
  const { width, height } = box.getBoundingClientRect();
  const tall = (element: HTMLElement | null) => (element ? element.offsetHeight + 4 : 0); // 4: its margin
  const longest = Math.max(0, ...[...box.querySelectorAll<HTMLElement>("[data-room]")].map(tall));
  const shown = reason.value ? tall(box.querySelector('[data-testid="tree-menu-reason"]')) : 0;
  const room = longest ? longest - shown : 0; // what the menu may still grow by
  at.value = {
    left: Math.max(0, Math.min(props.x, window.innerWidth - Math.ceil(width))),
    top: Math.max(0, Math.min(props.y, window.innerHeight - Math.ceil(height) - room)),
  };
  edges(); // what scrolls changes with the line and with the window; scrolling itself says so
}
async function onResize(): Promise<void> {
  await fit();
  showActive();
  edges();
}
watch(() => [props.x, props.y], () => {
  tried.value = null;
  void fit();
});
watch(reason, async (shown) => {
  await fit();
  if (!shown) return;
  await nextTick();
  root.value?.querySelector('[data-testid="tree-menu-reason"]')?.scrollIntoView?.({ block: "nearest" });
  edges();
});

function onKeydown(event: KeyboardEvent): void {
  const n = props.items.length;
  switch (event.key) {
    case "ArrowDown":
      active.value = (active.value + 1) % n;
      break;
    case "ArrowUp":
      active.value = (active.value - 1 + n) % n;
      break;
    case "Home":
      active.value = 0;
      break;
    case "End":
      active.value = n - 1;
      break;
    case "Enter":
    case " ":
      activate(active.value);
      break;
    case "Escape":
      emit("close", "escape");
      break;
    case "Tab":
      emit("close", "tab");
      return; // Tab moves on: do not trap or swallow it
    default:
      return;
  }
  event.preventDefault();
  event.stopPropagation();
  // In a window too short for it the menu scrolls, and the keys go where they can be seen. Not on a
  // pointer move: scrolling under the pointer would move it on to the next item.
  void nextTick(showActive);
}

function onOutside(event: MouseEvent): void {
  if (root.value && !root.value.contains(event.target as Node)) emit("close", "outside");
}

onMounted(() => {
  void fit();
  root.value?.focus();
  document.addEventListener("mousedown", onOutside, true);
  window.addEventListener("resize", onResize);
});
onBeforeUnmount(() => {
  document.removeEventListener("mousedown", onOutside, true);
  window.removeEventListener("resize", onResize);
});
</script>

<template>
  <div
    ref="root"
    class="serat-tree-menu"
    role="menu"
    tabindex="-1"
    :aria-label="label"
    :aria-activedescendant="`serat-tree-menu-${active}`"
    :style="{ left: at.left + 'px', top: at.top + 'px' }"
    data-testid="tree-context-menu"
    @keydown="onKeydown"
    @scroll="edges"
  >
    <!-- Not buttons: they cover what is under them, and a click on one does nothing. -->
    <div v-if="more.up" class="serat-tree-menu-edge up" aria-hidden="true" data-testid="tree-menu-more-up" @click.stop>
      <span><svg width="10" height="6" viewBox="0 0 10 6"><path d="M1 5l4-4 4 4" /></svg></span>
    </div>
    <div
      v-for="(item, i) in items"
      :id="`serat-tree-menu-${i}`"
      :key="item.id"
      class="serat-tree-menu-item"
      :class="{ active: i === active, disabled: !item.enabled }"
      role="menuitem"
      :aria-disabled="!item.enabled"
      :title="!item.enabled ? item.reason : undefined"
      :aria-description="!item.enabled ? item.reason : undefined"
      :data-item="item.id"
      @mousemove="active = i"
      @click="onClick($event, i)"
    >
      <span class="serat-tree-menu-label">{{ item.label }}</span>
      <span v-if="item.accel?.length" class="serat-tree-menu-accel" aria-hidden="true" data-accel>{{ item.accel.join(" ") }}</span>
      <span v-if="item.spoken?.length" class="serat-tree-menu-spoken" data-spoken>, shortcut {{ item.spoken.join(" ") }}</span>
    </div>
    <!-- Always there, so that what appears in it is spoken. -->
    <div class="serat-tree-menu-reason" :class="{ shown: reason }" role="status" data-testid="tree-menu-reason">{{ reason }}</div>
    <div v-for="text in reasons" :key="text" class="serat-tree-menu-reason shown room" aria-hidden="true" data-room>{{ text }}</div>
    <div v-if="more.down" class="serat-tree-menu-edge down" aria-hidden="true" data-testid="tree-menu-more-down" @click.stop>
      <span><svg width="10" height="6" viewBox="0 0 10 6"><path d="M1 1l4 4 4-4" /></svg></span>
    </div>
  </div>
</template>

<style scoped>
.serat-tree-menu {
  position: fixed;
  z-index: 20;
  width: max-content; /* the window's edge does not squeeze it before it is placed */
  min-width: 12rem;
  max-width: 100vw;
  max-height: 100vh;
  box-sizing: border-box;
  overflow-y: auto;
  overscroll-behavior: contain; /* the wheel stops at the menu's ends */
  scrollbar-width: none; /* a scrollbar taking room would change the menu's width */
  scroll-padding-block: 16px; /* the active item is never under an edge strip */
  padding: 4px 0;
  outline: none;
  background: var(--serat-surface-overlay);
  box-shadow: var(--serat-elevation-overlay);
  border: 1px solid var(--serat-border-hairline);
}
.serat-tree-menu-item {
  display: flex;
  justify-content: space-between;
  gap: 1.5rem;
  padding: 4px 12px;
  cursor: pointer;
}
.serat-tree-menu-accel {
  color: var(--serat-text-secondary);
}
.serat-tree-menu-spoken {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.serat-tree-menu-item.active {
  background: var(--serat-surface-selected);
}
.serat-tree-menu-item.disabled {
  color: var(--serat-text-tertiary); /* disabled, so exempt from 4.5:1 */
  cursor: default;
}
.serat-tree-menu-item.disabled.active {
  color: var(--serat-text-secondary); /* readable while it explains itself */
}
.serat-tree-menu-item.disabled .serat-tree-menu-accel {
  color: inherit;
}
/* No height of its own, so nothing moves when it comes or goes; -4px takes it over the menu's padding. */
.serat-tree-menu-edge {
  position: sticky;
  z-index: 1;
  height: 0;
}
.serat-tree-menu-edge.up {
  top: -4px;
}
.serat-tree-menu-edge.down {
  bottom: -4px;
}
.serat-tree-menu-edge span {
  position: absolute;
  left: 0;
  right: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  height: 16px;
  background: var(--serat-surface-overlay);
  color: var(--serat-text-secondary);
}
.serat-tree-menu-edge.up span {
  top: 0;
}
.serat-tree-menu-edge.down span {
  bottom: 0;
}
.serat-tree-menu-edge path {
  fill: none;
  stroke: currentColor;
  stroke-width: 1.5;
}
.serat-tree-menu-reason.shown {
  width: 0;
  min-width: 100%; /* wraps inside the menu's width and does not widen it */
  box-sizing: border-box;
  margin-top: 4px;
  padding: 4px 12px;
  border-top: 1px solid var(--serat-border-hairline);
  color: var(--serat-text-secondary);
  overflow-wrap: anywhere;
}
.serat-tree-menu-reason.room {
  position: absolute;
  top: 0;
  visibility: hidden;
}
</style>
