// Shared popup reactive controller (crux#279, crux#284): manages `popover="manual"` lifecycle, page-wide layer
// registration, anchor positioning, exit animation presence with `inert`, optional modal side effects, and a resilient
// focus-return chain.

import type { ReactiveController, ReactiveControllerHost } from "lit";
import {
  captureSnapshots,
  type FallbackSnapshot,
  findSurvivingFocusable,
  isFocusableCandidate,
} from "./focus-recovery.ts";
import {
  composedContains,
  getDeepActiveElement,
  isInActiveOverlay,
  type LayerDismissReason,
  type LayerEntry,
  registerLayer,
} from "./layers.ts";
import { acquireModalInert, acquireScrollLock } from "./modal.ts";
import { clearPosition, type PositionOptions, trackPosition } from "./position.ts";
import { animateIn, animateOut } from "./presence.ts";

export type PopupDismissReason = LayerDismissReason | "programmatic";
export type PopupOption<T> = T | (() => T);

function resolveOption<T>(option: PopupOption<T> | undefined): T | undefined {
  return typeof option === "function" ? (option as () => T)() : option;
}

export interface PopupOptions {
  /** Whether the popup should be open; when omitted, `show()` and `close()` manage state internally. */
  isOpen?: () => boolean;
  /** The `[popover="manual"]` element rendered for this popup. */
  content: () => HTMLElement | null;
  /** Anchor element for positioning and default focus-return fallback. */
  anchor?: () => HTMLElement | null;
  /** Trigger element excluded from outside dismissal and tried after `returnFocusTo`. */
  trigger?: () => HTMLElement | null;
  /** Explicit focus-return target tried first on close. */
  returnFocusTo?: () => HTMLElement | null;
  /** Anchor positioning options, `false` to skip positioning, or a getter evaluated when the popup opens. */
  position?: PopupOption<PositionOptions | false>;
  /** Whether clicking/tapping outside dismisses the popup. Default `true`. */
  closeOnOutsideClick?: boolean;
  /** Whether Escape dismisses the popup. Default `true`. */
  closeOnEscape?: boolean;
  /** Whether focus leaving the layer dismisses the popup, or a getter evaluated when the popup opens. Default `false`. */
  closeOnFocusOut?: PopupOption<boolean>;
  /** Enable modal scroll locking and outside `inert`, or a getter evaluated when the popup opens. Default `false`. */
  modal?: PopupOption<boolean>;
  /** Explicit parent layer element if not inferable from composed DOM ancestry. */
  parent?: () => HTMLElement | null;
  /** Extra containment check for elements excluded from outside dismissal and focus-out. */
  contains?: (target: EventTarget, path: EventTarget[]) => boolean;
  /** Called when user dismissal (Escape, outside click, or focus-out) requests closing. */
  onRequestClose?: (reason: PopupDismissReason, event?: Event) => void;
  /** Called after the popup opens and positions. */
  onOpen?: () => void;
  /** Called after the popup closes and cleans up. */
  onClose?: (reason: PopupDismissReason) => void;
}

export class PopupController implements ReactiveController {
  private readonly host: ReactiveControllerHost & HTMLElement;
  private readonly options: PopupOptions;
  private internalOpen = false;
  private active = false;
  private activeModal = false;
  private exiting = false;
  private previouslyFocused: HTMLElement | null = null;
  private snapshots: FallbackSnapshot[] = [];
  private layerEntry?: LayerEntry;
  private unregisterLayer?: () => void;
  private stopPosition?: () => void;
  private positionedContent: HTMLElement | null = null;
  private releaseScroll?: () => void;
  private releaseInert?: () => void;
  private cancelEnter?: () => void;
  private cancelExit?: () => void;

  constructor(host: ReactiveControllerHost & HTMLElement, options: PopupOptions) {
    this.host = host;
    this.options = options;
    host.addController(this);
  }

  /** Whether the popup layer is currently active. */
  get isOpen(): boolean {
    return this.active;
  }

  /** Whether the popup surface should stay mounted (while open or animating out). */
  get isMounted(): boolean {
    return this.active || this.exiting;
  }

  /** Opens the popup when managing open state internally, or requests a host update. */
  show() {
    this.captureBeforeOpen();
    if (!this.options.isOpen) {
      this.internalOpen = true;
      this.host.requestUpdate();
    }
  }

  /** Closes the popup (running exit animations if present) without calling `onRequestClose`. */
  close(opts: { reason?: PopupDismissReason; returnFocus?: boolean } = {}) {
    if (!this.options.isOpen) this.internalOpen = false;
    if (!this.active) return;
    this.deactivate(opts.reason ?? "programmatic", opts.returnFocus);
  }

  /** Repositions the popup against its anchor if currently open. */
  reposition() {
    if (!this.active) return;
    this.startPosition();
  }

  hostUpdated() {
    const shouldBeOpen = this.options.isOpen ? this.options.isOpen() : this.internalOpen;
    if (shouldBeOpen && !this.active) {
      this.activate();
    } else if (!shouldBeOpen && this.active) {
      this.deactivate("programmatic");
    }
  }

  hostDisconnected() {
    this.cancelEnter?.();
    this.cancelEnter = undefined;
    if (this.exiting) {
      this.cancelExit?.();
      this.cancelExit = undefined;
      this.exiting = false;
      this.stopPosition?.();
      this.stopPosition = undefined;
      if (this.positionedContent) {
        clearPosition(this.positionedContent);
        this.positionedContent = null;
      }
      const content = this.options.content();
      if (content?.isConnected && content.matches(":popover-open")) {
        try {
          content.hidePopover();
        } catch {
          // Ignore if element cannot hide mid-teardown.
        }
      }
      this.previouslyFocused = null;
      this.snapshots = [];
    }
    this.deactivate("programmatic");
  }

  private captureBeforeOpen() {
    if (this.active) return;
    this.previouslyFocused = getDeepActiveElement();
    const start = this.options.trigger?.() ?? this.options.anchor?.() ?? this.previouslyFocused ?? this.host;
    this.snapshots = captureSnapshots(start);
  }

  private activate() {
    const content = this.options.content();
    if (!content || !content.isConnected) return;
    if (this.exiting) {
      this.cancelExit?.();
      this.cancelExit = undefined;
      this.exiting = false;
    }
    if (!this.previouslyFocused && !this.snapshots.length) {
      this.captureBeforeOpen();
    }
    this.active = true;

    const wasPopoverOpen = content.matches(":popover-open");
    if (!wasPopoverOpen) {
      try {
        content.showPopover();
      } catch {
        this.active = false;
        return;
      }
    }

    const modal = resolveOption(this.options.modal) ?? false;
    const closeOnFocusOut = resolveOption(this.options.closeOnFocusOut) ?? false;
    this.activeModal = modal;

    const entry: LayerEntry = {
      element: () => this.options.content(),
      trigger: () => this.options.trigger?.() ?? this.options.anchor?.() ?? null,
      parent: this.options.parent,
      contains: this.options.contains,
      closeOnEscape: this.options.closeOnEscape ?? true,
      closeOnOutsideClick: this.options.closeOnOutsideClick ?? true,
      closeOnFocusOut,
      modal,
      onDismiss: (reason, event) => {
        this.deactivate(reason);
        this.options.onRequestClose?.(reason, event);
      },
    };
    this.layerEntry = entry;
    this.unregisterLayer = registerLayer(entry);

    if (modal) {
      this.releaseScroll = acquireScrollLock();
      this.releaseInert = acquireModalInert(content);
    }

    this.startPosition();
    if (!wasPopoverOpen) {
      this.cancelEnter?.();
      this.cancelEnter = animateIn(content);
    }
    this.options.onOpen?.();
  }

  private startPosition() {
    this.stopPosition?.();
    this.stopPosition = undefined;
    const position = resolveOption(this.options.position);
    if (position === false) {
      if (this.positionedContent) {
        clearPosition(this.positionedContent);
        this.positionedContent = null;
      }
      return;
    }
    const content = this.options.content();
    const anchor = this.options.anchor?.() ?? this.options.trigger?.() ?? null;
    if (content && anchor) {
      if (this.positionedContent && this.positionedContent !== content) {
        clearPosition(this.positionedContent);
      }
      this.positionedContent = content;
      this.stopPosition = trackPosition(anchor, content, position);
    } else if (this.positionedContent) {
      clearPosition(this.positionedContent);
      this.positionedContent = null;
    }
  }

  private deactivate(reason: PopupDismissReason, explicitReturnFocus?: boolean) {
    if (!this.active) return;
    this.active = false;
    this.cancelEnter?.();
    this.cancelEnter = undefined;

    const content = this.options.content();
    const trigger = this.options.trigger?.() ?? this.options.anchor?.() ?? null;
    const activeBeforeHide = getDeepActiveElement();
    const wasModal = this.activeModal;
    this.activeModal = false;
    const shouldReturn =
      explicitReturnFocus !== undefined
        ? explicitReturnFocus
        : reason === "escape" || (wasModal && reason === "outside")
          ? true
          : reason === "outside" || reason === "focus"
            ? false
            : !!content &&
              !!activeBeforeHide &&
              (composedContains(content, activeBeforeHide) || (!!trigger && composedContains(trigger, activeBeforeHide)));

    const ownEntry = this.layerEntry;
    this.layerEntry = undefined;
    this.unregisterLayer?.();
    this.unregisterLayer = undefined;

    this.releaseInert?.();
    this.releaseInert = undefined;
    this.releaseScroll?.();
    this.releaseScroll = undefined;

    const anotherOverlayHasFocus = isInActiveOverlay(activeBeforeHide, ownEntry);
    if (shouldReturn && !anotherOverlayHasFocus) {
      this.returnFocus(content);
    }

    const finish = () => {
      this.exiting = false;
      this.cancelExit = undefined;
      this.stopPosition?.();
      this.stopPosition = undefined;
      if (this.positionedContent) {
        clearPosition(this.positionedContent);
        this.positionedContent = null;
      }
      if (content?.isConnected && content.matches(":popover-open")) {
        try {
          content.hidePopover();
        } catch {
          // Ignore if element cannot hide mid-teardown.
        }
      }
      this.previouslyFocused = null;
      this.snapshots = [];
      this.options.onClose?.(reason);
      this.host.requestUpdate();
    };

    if (!content || !content.isConnected) {
      finish();
      return;
    }

    this.exiting = true;
    this.cancelExit = animateOut(content, finish);
  }

  private returnFocus(content: HTMLElement | null) {
    const candidates: (HTMLElement | null | undefined)[] = [
      this.options.returnFocusTo?.(),
      this.options.trigger?.() ?? this.options.anchor?.(),
      this.previouslyFocused && (!content || !composedContains(content, this.previouslyFocused))
        ? this.previouslyFocused
        : null,
    ];
    for (const candidate of candidates) {
      if (candidate && isFocusableCandidate(candidate, false) && this.tryFocus(candidate)) {
        return;
      }
    }
    const fallback = findSurvivingFocusable(this.snapshots, content);
    if (fallback) this.tryFocus(fallback);
  }

  private tryFocus(el: HTMLElement): boolean {
    el.focus();
    const active = getDeepActiveElement();
    return !!active && (active === el || composedContains(el, active));
  }
}
