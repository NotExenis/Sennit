// What Rust calls: load a model, turn samples into text, free it. No exception leaves this file.
#include "parakeet.h"

#include <string>

extern "C" {

parakeet_context * sennit_parakeet_load(const char * path) {
    try {
        // It would write its internals to the terminal.
        parakeet_log_set([](ggml_log_level, const char *, void *) {}, nullptr);
        parakeet_context_params params = parakeet_context_default_params();
        params.use_gpu = false;
        return parakeet_init_from_file_with_params(path, params);
    } catch (...) {
        return nullptr;
    }
}

// Gives the text to `take` in pieces; returns 0 when it worked. Not for two threads at once.
int sennit_parakeet_run(parakeet_context * ctx, const float * samples, int count, int threads,
                        void (*take)(const char * text, void * to), void * to) {
    try {
        parakeet_full_params params = parakeet_full_default_params(PARAKEET_SAMPLING_GREEDY);
        params.n_threads  = threads;
        params.no_context = true;
        const int result = parakeet_full(ctx, params, samples, count);
        if (result != 0) {
            return result;
        }
        const int segments = parakeet_full_n_segments(ctx);
        for (int i = 0; i < segments; i++) {
            if (const char * text = parakeet_full_get_segment_text(ctx, i)) {
                take(text, to);
            }
        }
        return 0;
    } catch (...) {
        return -100;
    }
}

void sennit_parakeet_free(parakeet_context * ctx) {
    parakeet_free(ctx);
}

}
