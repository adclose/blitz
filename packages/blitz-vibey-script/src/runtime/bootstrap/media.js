    // Sounds and videos aren't played yet. Pages can tell, and don't fail for lack of the functions.
    // https://html.spec.whatwg.org/#media-elements
    {
        const define = (prototype, properties) => {
            Object.defineProperties(prototype, Object.getOwnPropertyDescriptors(properties));
        };
        const unsupported = () => new DOMException("The media can't be played", "NotSupportedError");
        class TimeRanges {
            get length() { return 0; }
            start() { throw new DOMException("There is no such range", "IndexSizeError"); }
            end() { throw new DOMException("There is no such range", "IndexSizeError"); }
        }
        class MediaError {
            get code() { return 4; }
            get message() { return "The format isn't supported"; }
        }
        class TextTrackList extends EventTarget {
            get length() { return 0; }
            getTrackById() { return null; }
            *[Symbol.iterator]() {}
        }
        for (const constructor of [TimeRanges, MediaError, TextTrackList]) {
            Object.defineProperty(globalThis, constructor.name, { value: constructor, writable: true, configurable: true });
        }
        const states = new WeakMap();
        const stateOf = (element) => {
            if (!states.has(element)) {
                states.set(element, { volume: 1, muted: element.defaultMuted, rate: 1, defaultRate: 1, tracks: new TextTrackList() });
            }
            return states.get(element);
        };
        const sourceOf = (element) => element.src || element.querySelector("source")?.src || "";
        const fire = (element, type) => setTimeout(() => element.dispatchEvent(new Event(type)));
        const number = (value, name) => {
            value = Number(value);
            if (!Number.isFinite(value)) throw new TypeError(`${name} has to be a number`);
            return value;
        };
        define(HTMLMediaElement.prototype, {
            play() {
                return Promise.reject(unsupported());
            },
            pause() {},
            load() { if (sourceOf(this)) fire(this, "error"); },
            canPlayType() { return ""; },
            fastSeek() {},
            get paused() { return true; },
            get ended() { return false; },
            get seeking() { return false; },
            get currentSrc() { return sourceOf(this); },
            get currentTime() { return 0; },
            set currentTime(value) { number(value, "currentTime"); },
            get duration() { return NaN; },
            get readyState() { return 0; },
            get networkState() { return this.hasAttribute("src") || this.querySelector("source") ? 3 : 0; },
            get error() { return sourceOf(this) ? new MediaError() : null; },
            get buffered() { return new TimeRanges(); },
            get played() { return new TimeRanges(); },
            get seekable() { return new TimeRanges(); },
            get textTracks() { return stateOf(this).tracks; },
            get srcObject() { return stateOf(this).source ?? null; },
            set srcObject(value) { stateOf(this).source = value; },
            get preservesPitch() { return true; },
            set preservesPitch(value) {},
            get muted() { return stateOf(this).muted; },
            set muted(value) {
                stateOf(this).muted = !!value;
                fire(this, "volumechange");
            },
            get volume() { return stateOf(this).volume; },
            set volume(value) {
                value = number(value, "volume");
                if (value < 0 || value > 1) throw new DOMException("The volume has to be between 0 and 1", "IndexSizeError");
                stateOf(this).volume = value;
                fire(this, "volumechange");
            },
            get playbackRate() { return stateOf(this).rate; },
            set playbackRate(value) {
                stateOf(this).rate = number(value, "playbackRate");
                fire(this, "ratechange");
            },
            get defaultPlaybackRate() { return stateOf(this).defaultRate; },
            set defaultPlaybackRate(value) { stateOf(this).defaultRate = number(value, "defaultPlaybackRate"); },
        });
        define(HTMLVideoElement.prototype, {
            get videoWidth() { return 0; },
            get videoHeight() { return 0; },
            requestPictureInPicture() { return Promise.reject(unsupported()); },
            getVideoPlaybackQuality() { return { creationTime: performance.now(), totalVideoFrames: 0, droppedVideoFrames: 0 }; },
            requestVideoFrameCallback() { return 0; },
            cancelVideoFrameCallback() {},
        });
        [
            ["NETWORK_EMPTY", "NETWORK_IDLE", "NETWORK_LOADING", "NETWORK_NO_SOURCE"],
            ["HAVE_NOTHING", "HAVE_METADATA", "HAVE_CURRENT_DATA", "HAVE_FUTURE_DATA", "HAVE_ENOUGH_DATA"],
        ].forEach((names) => names.forEach((name, value) => {
            for (const target of [HTMLMediaElement, HTMLMediaElement.prototype]) {
                Object.defineProperty(target, name, { value, enumerable: true });
            }
        }));
    }
