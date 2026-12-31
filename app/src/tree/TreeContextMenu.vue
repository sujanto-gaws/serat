<!--
  The tree's context menu (file-tree.md: right-click, Shift-F10, the Menu key; components.md menu
  pattern). `role="menu"` with `menuitem`s; focus moves into the menu and an item is active through
  `aria-activedescendant`. Unavailable entries are Disabled, not hidden: greyed, `aria-disabled`,
  with a tooltip saying why; they stay navigable but never activate. Trying one shows the reason in a line at
  the foot of the menu (file-tree.md, "Why a menu item is greyed"), since no tooltip appears to the keyboard.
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

function activate(index: number): void {
  const item = props.items[index];
  if (!item) return;
  active.value = index; // a click without a move before it
  if (item.enabled) emit("select", item.id);
  else void nextTick(() => (tried.value = index)); // after the watcher above has run for the move
}

/** Where the menu is: at the point asked for, moved as far as it takes to stay inside the window. */
const at = ref({ left: props.x, top: props.y });
async function fit(): Promise<void> {
  await nextTick();
  const box = root.value;
  if (!box) return;
  // Rounded up: a fraction of a pixel short of its width, a label would wrap.
  const { width, height } = box.getBoundingClientRect();
  at.value = {
    left: Math.max(0, Math.min(props.x, window.innerWidth - Math.ceil(width))),
    top: Math.max(0, Math.min(props.y, window.innerHeight - Math.ceil(height))),
  };
}
watch(() => [props.x, props.y], () => {
  tried.value = null;
  void fit();
});
watch(reason, async (shown) => {
  await fit();
  if (!shown) return;
  await nextTick();
  root.value?.querySelector(".serat-tree-menu-reason")?.scrollIntoView?.({ block: "nearest" });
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
  void nextTick(() => root.value?.querySelector(`#serat-tree-menu-${active.value}`)?.scrollIntoView?.({ block: "nearest" }));
}

function onOutside(event: MouseEvent): void {
  if (root.value && !root.value.contains(event.target as Node)) emit("close", "outside");
}

onMounted(() => {
  void fit();
  root.value?.focus();
  document.addEventListener("mousedown", onOutside, true);
});
onBeforeUnmount(() => document.removeEventListener("mousedown", onOutside, true));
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
  >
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
      @click="activate(i)"
    >
      <span class="serat-tree-menu-label">{{ item.label }}</span>
      <span v-if="item.accel?.length" class="serat-tree-menu-accel" aria-hidden="true" data-accel>{{ item.accel.join(" ") }}</span>
      <span v-if="item.spoken?.length" class="serat-tree-menu-spoken" data-spoken>, shortcut {{ item.spoken.join(" ") }}</span>
    </div>
    <!-- Always there, so that what appears in it is spoken. -->
    <div class="serat-tree-menu-reason" :class="{ shown: reason }" role="status" data-testid="tree-menu-reason">{{ reason }}</div>
  </div>
</template>

<style scoped>
.serat-tree-menu {
  position: fixed;
  z-index: 20;
  width: max-content; /* the window's edge does not squeeze it before it is placed */
  min-width: 12rem;
  max-height: 100vh;
  box-sizing: border-box;
  overflow-y: auto;
  scrollbar-width: none; /* a scrollbar taking room would change the menu's width */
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
  color: var(--serat-text-secondary);
  cursor: default;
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
</style>
