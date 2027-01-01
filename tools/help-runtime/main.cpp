// SPDX-License-Identifier: GPL-3.0-or-later
// One local passage selection per process. The parent checks the model and owns the
// deadline and cancellation. No chat server, tools, plugins or prompt log.
#include <llama.h>
#include <algorithm>
#include <array>
#include <iostream>
#include <memory>
#include <string>
#include <vector>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

namespace {
constexpr int context_size = 4096;
constexpr int max_answer = 2;
constexpr int max_input = 32768;

bool append(std::vector<llama_token> &tokens, const llama_vocab *vocab,
            const std::string &text, bool special) {
    std::array<llama_token, context_size> tmp;
    const int n = llama_tokenize(vocab, text.data(), int(text.size()), tmp.data(),
                                 int(tmp.size()), false, special);
    if (n <= 0 || tokens.size() + n > context_size - max_answer) return false;
    tokens.insert(tokens.end(), tmp.begin(), tmp.begin() + n);
    return true;
}

int complete(const std::string &path, const std::string &system, const std::string &question, char last) {
    auto params = llama_model_default_params();
#ifdef __APPLE__
    params.n_gpu_layers = 99;
#else
    params.n_gpu_layers = 0;
#endif
    std::unique_ptr<llama_model, decltype(&llama_model_free)> model(
        llama_model_load_from_file(path.c_str(), params), llama_model_free);
    if (!model) return 3;
    const auto *vocab = llama_model_get_vocab(model.get());
    // Liquid's non-thinking, single-turn chat template. Only the delimiters
    // may produce control tokens, even when a question quotes a delimiter.
    std::vector<llama_token> tokens;
    const auto bos = llama_vocab_bos(vocab);
    if (bos != LLAMA_TOKEN_NULL) tokens.push_back(bos);
    if (!append(tokens, vocab, "<|im_start|>system\n", true) ||
        !append(tokens, vocab, system, false) ||
        !append(tokens, vocab, "<|im_end|>\n<|im_start|>user\n", true) ||
        !append(tokens, vocab, question, false) ||
        !append(tokens, vocab, "<|im_end|>\n<|im_start|>assistant\n<think></think>", true)) return 4;

    auto cp = llama_context_default_params();
    cp.n_ctx = context_size;
    cp.n_batch = 512;
    cp.n_threads = cp.n_threads_batch = 4;
    std::unique_ptr<llama_context, decltype(&llama_free)> ctx(
        llama_init_from_model(model.get(), cp), llama_free);
    if (!ctx) return 5;
    std::unique_ptr<llama_batch_ext, decltype(&llama_batch_ext_free)> batch(
        llama_batch_ext_init(ctx.get()), llama_batch_ext_free);
    std::unique_ptr<llama_sampler, decltype(&llama_sampler_free)> sampler(
        llama_sampler_chain_init(llama_sampler_chain_default_params()), llama_sampler_free);
    if (!batch || !sampler) return 5;
    // A label, never model-authored instructions. The editor validates the
    // label against this question's passages before rendering manual text.
    const std::string rule = last == 'A' ? "root ::= [A]\n" : std::string("root ::= [A-") + last + "]\n";
    auto *grammar = llama_sampler_init_grammar(vocab, rule.c_str(), "root");
    if (!grammar) return 5;
    llama_sampler_chain_add(sampler.get(), grammar);
    llama_sampler_chain_add(sampler.get(), llama_sampler_init_greedy());

    std::string answer;
    const auto limit = tokens.size() + max_answer;
    size_t pos = 0;
    while (tokens.size() < limit) {
        llama_batch_ext_clear(batch.get());
        const size_t end = std::min(tokens.size(), pos + cp.n_batch);
        for (; pos < end; ++pos) {
            int ix = llama_batch_ext_add_token(batch.get(), 0, tokens[pos]);
            const auto at = static_cast<llama_pos>(pos);
            if (ix < 0 || !llama_batch_ext_set_pos(batch.get(), ix, &at)) return 6;
            if (pos + 1 == tokens.size() && !llama_batch_ext_set_output_logits(batch.get(), ix, true)) return 6;
        }
        if (llama_process(ctx.get(), LLAMA_PROCESS_TYPE_DECODE, batch.get())) return 6;
        if (pos < tokens.size()) continue;
        const auto token = llama_sampler_sample(sampler.get(), ctx.get(), -1);
        if (llama_vocab_is_eog(vocab, token)) {
            if (answer.size() != 1 || answer[0] < 'A' || answer[0] > last) return 7;
            std::cout << answer;
            return std::cout.good() ? 0 : 7;
        }
        char piece[512];
        const int size = llama_token_to_piece(vocab, token, piece, sizeof(piece), 0, false);
        if (size < 0 || answer.size() + size > 1) return 7;
        answer.append(piece, size);
        tokens.push_back(token);
    }
    // The caller can show the manual evidence instead of an incomplete reply.
    return 7;
}
} // namespace

int main(int argc, char **argv) {
    // Only the last valid letter is passed on the command line. Keep the
    // prompt, manual text and model path on the private pipe.
    if (argc > 2) return 2;
    const std::string bound = argc == 2 ? argv[1] : "W";
    if (bound.size() != 1 || bound[0] < 'A' || bound[0] > 'W') return 2;
#ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    std::array<char, max_input + 1> bytes;
    std::cin.read(bytes.data(), bytes.size());
    const auto n = std::cin.gcount();
    if (n <= 0 || n > max_input || std::cin.bad()) return 2;
    const std::string input(bytes.data(), size_t(n));
    const auto a = input.find('\0');
    if (a == 0 || a == input.npos) return 2;
    const auto b = input.find('\0', a + 1);
    if (b == input.npos || b == a + 1 || b + 1 == input.size() ||
        input.find('\0', b + 1) != input.npos) return 2;
    llama_backend_init();
    int result = complete(input.substr(0, a), input.substr(a + 1, b - a - 1), input.substr(b + 1), bound[0]);
    llama_backend_free();
    return result;
}
