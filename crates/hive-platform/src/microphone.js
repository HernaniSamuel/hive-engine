// The capture of the player's microphone on the web (ADR 0029), run by the
// browser on its audio thread; `microphone.rs` embeds and loads it.
//
// The browser hands over 128 frames at a time. Posting each would mean some 375
// messages a second to the page's thread, so they are gathered into blocks of
// 1024 mono samples (about 21 ms at 48 kHz). Its outputs are never written:
// they stay silent, and the voice is not played from here.
class HiveMicrophone extends AudioWorkletProcessor {
    constructor() {
        super();
        this.block = new Float32Array(1024);
        this.filled = 0;
    }

    process(inputs) {
        const channels = inputs[0];
        if (channels.length > 0) {
            for (let frame = 0; frame < channels[0].length; frame += 1) {
                let sum = 0;
                for (const channel of channels) {
                    sum += channel[frame];
                }
                this.block[this.filled] = sum / channels.length;
                this.filled += 1;
                if (this.filled === this.block.length) {
                    // Nothing is transferred, so the message is a copy and the
                    // block is filled again.
                    this.port.postMessage(this.block);
                    this.filled = 0;
                }
            }
        }
        return true;
    }
}

registerProcessor("hive-microphone", HiveMicrophone);
