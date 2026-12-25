#pragma once

#include "d2d.h"
#include <WeaselIPC.h>
#include <algorithm>
#include <cmath>
#include <string>
#include <vector>

namespace weasel {

struct AiSpanItem {
  int style = 0;
  std::wstring text;
};

struct AiAuxModel {
  std::vector<AiSpanItem> header;
  std::vector<AiSpanItem> body;
  std::wstring preedit;
  bool is_busy = false;
  LONG64 rendered_seq = 0;
};

struct AiBtnDef {
  const wchar_t* label;
  uint32_t keycode;
  int kind;  // 0=neutral, 1=primary(check), 2=green(polish)
};

inline const AiBtnDef* GetAiBtnDefs(size_t& count) {
  static const AiBtnDef kBtns[] = {
      {L"\x67E5\x9519", WEASEL_AI_KEY_BTN_CHECK, 1},   // 查错
      {L"\x6DA6\x8272", WEASEL_AI_KEY_BTN_POLISH, 2},  // 润色
      {L"\x4E0A\x5C4F", WEASEL_AI_KEY_BTN_COMMIT, 0},  // 上屏
      {L"\x6E05\x7A7A", WEASEL_AI_KEY_BTN_CLEAR, 0},   // 清空
      {L"\x2699", WEASEL_AI_KEY_BTN_SETTINGS, 0},      // ⚙
  };
  count = sizeof(kBtns) / sizeof(kBtns[0]);
  return kBtns;
}

inline bool IsAiBufAux(const std::wstring& s) {
  static const std::wstring kMagic(WEASEL_AI_AUX_MAGIC);
  return s.size() >= kMagic.size() && s.compare(0, kMagic.size(), kMagic) == 0;
}

inline AiAuxModel ParseAiBufAux(const std::wstring& s) {
  AiAuxModel m;
  static const std::wstring kMagic(WEASEL_AI_AUX_MAGIC);
  if (!IsAiBufAux(s))
    return m;
  size_t pos = kMagic.size();
  bool in_body = false;
  while (pos < s.size()) {
    size_t sep = s.find(WEASEL_AI_AUX_SEP, pos);
    if (sep == std::wstring::npos)
      sep = s.size();
    if (sep > pos) {
      int code = static_cast<int>(s[pos]) - static_cast<int>(L'A');
      std::wstring txt = s.substr(pos + 1, sep - pos - 1);
      if (code == 19) {
        if (!txt.empty())
          m.rendered_seq = _wcstoi64(txt.c_str(), nullptr, 10);
      } else if (code == 18) {
        in_body = true;
      } else if (!txt.empty()) {
        if (code == 14)
          m.is_busy = true;
        if (code == 7) {
          // Keep live Rime preedit on its own dedicated row below the buffer card
          m.preedit += txt;
        } else if (in_body || code < 10) {
          m.body.push_back({code, std::move(txt)});
        } else {
          m.header.push_back({code, std::move(txt)});
        }
      }
    }
    pos = (sep < s.size()) ? (sep + 1) : s.size();
  }
  return m;
}

inline uint32_t AiRgba(uint8_t r, uint8_t g, uint8_t b, uint8_t a = 255) {
  return (static_cast<uint32_t>(a) << 24) | (static_cast<uint32_t>(b) << 16) |
         (static_cast<uint32_t>(g) << 8) | static_cast<uint32_t>(r);
}

inline D2D1_COLOR_F AiColorF(uint32_t abgr) {
  float a = ((abgr >> 24) & 0xFF) / 255.0f;
  float b = ((abgr >> 16) & 0xFF) / 255.0f;
  float g = ((abgr >> 8) & 0xFF) / 255.0f;
  float r = (abgr & 0xFF) / 255.0f;
  return D2D1::ColorF(r, g, b, a);
}

inline bool IsAiDarkBack(uint32_t back_abgr) {
  float r = static_cast<float>(back_abgr & 0xFF);
  float g = static_cast<float>((back_abgr >> 8) & 0xFF);
  float b = static_cast<float>((back_abgr >> 16) & 0xFF);
  return (0.299f * r + 0.587f * g + 0.114f * b) < 128.0f;
}

inline std::wstring PickAiFontFace(const UIStyle& style) {
  if (!style.font_face.empty())
    return style.font_face;
  return L"Microsoft YaHei UI";
}

inline int AiHeaderFontPt(const UIStyle& style) {
  int base = style.font_point > 0 ? style.font_point : 14;
  return (std::max)(9, static_cast<int>(std::lround(base * 0.80)));
}

inline int AiBodyFontPt(const UIStyle& style) {
  return style.font_point > 0 ? style.font_point : 14;
}

struct AiCardMetrics {
  int total_w = 0;
  int total_h = 0;
  int row1_h = 0;
  int row2_top = 0;
  int row2_h = 0;
  int row3_top = 0;
  int row3_h = 0;
  int card_pad_x = 10;
  int card_pad_y = 7;
  int btn_h = 22;
  int btn_gap = 4;
  std::vector<int> btn_widths;
  std::wstring header_text;
  std::wstring body_text;
  std::wstring preedit_text;
};

inline AiCardMetrics MeasureAiAuxCard(const std::wstring& aux_str,
                                      const UIStyle& style,
                                      an<D2D>& pD2D) {
  AiCardMetrics out;
  if (!pD2D || !pD2D->m_pWriteFactory)
    return out;

  AiAuxModel model = ParseAiBufAux(aux_str);
  float dpi = pD2D->m_dpiScaleLayout > 0.1f ? pD2D->m_dpiScaleLayout : 1.0f;
  auto sc = [dpi](float v) -> int {
    return (std::max)(1, static_cast<int>(std::lround(v * dpi)));
  };

  std::wstring face = PickAiFontFace(style);
  PtTextFormat hdrFmt = pD2D->GetOrCreateTextFormat(face, AiHeaderFontPt(style),
                                                    DWRITE_WORD_WRAPPING_NO_WRAP);
  PtTextFormat bodyFmt = pD2D->GetOrCreateTextFormat(face, AiBodyFontPt(style),
                                                     DWRITE_WORD_WRAPPING_WRAP);
  if (!hdrFmt || !bodyFmt)
    return out;

  for (const auto& sp : model.header)
    out.header_text += sp.text;
  for (const auto& sp : model.body)
    out.body_text += sp.text;
  out.preedit_text = model.preedit;

  // Measure header text
  CSize hdrSz(0, sc(16));
  if (!out.header_text.empty()) {
    pD2D->GetTextSize(out.header_text, out.header_text.size(), hdrFmt, &hdrSz);
  }

  // Measure 5 pill buttons
  size_t btnCount = 0;
  const AiBtnDef* btns = GetAiBtnDefs(btnCount);
  out.btn_gap = sc(4);
  int btnPadX = sc(7);
  int btnPadY = sc(3);
  int btnsTotalW = 0;
  int maxBtnH = hdrSz.cy + btnPadY * 2;
  out.btn_widths.reserve(btnCount);
  for (size_t i = 0; i < btnCount; ++i) {
    std::wstring lbl(btns[i].label);
    CSize bsz(sc(22), hdrSz.cy);
    pD2D->GetTextSize(lbl, lbl.size(), hdrFmt, &bsz);
    int bw = bsz.cx + btnPadX * 2;
    out.btn_widths.push_back(bw);
    btnsTotalW += bw + (i > 0 ? out.btn_gap : 0);
    maxBtnH = (std::max)(maxBtnH, static_cast<int>(bsz.cy) + btnPadY * 2);
  }
  out.btn_h = maxBtnH;
  out.row1_h = (std::max)(static_cast<int>(hdrSz.cy), out.btn_h);

  int minCardW = sc(370);
  int maxCardW = sc(520);
  if (style.max_width > 0) {
    maxCardW = (std::max)(minCardW, static_cast<int>(style.max_width));
  }
  int row1W = hdrSz.cx + sc(16) + btnsTotalW;
  int cardW = (std::max)(minCardW, (std::min)(maxCardW, row1W));

  out.card_pad_x = sc(10);
  out.card_pad_y = sc(7);
  int curY = out.row1_h;

  // Row 2: Dedicated multi-line Buffer & Diff Card (ONLY buffered text, never merged with preedit)
  if (!out.body_text.empty()) {
    float wrapW = static_cast<float>((std::max)(sc(200), cardW - out.card_pad_x * 2));
    ComPtr<IDWriteTextLayout> layout;
    HRESULT hr = pD2D->m_pWriteFactory->CreateTextLayout(
        out.body_text.c_str(), static_cast<UINT32>(out.body_text.size()),
        bodyFmt.Get(), wrapW, 2000.0f, &layout);
    if (SUCCEEDED(hr) && layout) {
      layout->SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
      layout->SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
      UINT32 off = 0;
      for (const auto& sp : model.body) {
        UINT32 len = static_cast<UINT32>(sp.text.size());
        if (len > 0) {
          DWRITE_TEXT_RANGE rng{off, len};
          if (sp.style == 1 || sp.style == 2 || sp.style == 3) {
            layout->SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, rng);
          }
          if (sp.style == 2 || sp.style == 4) {
            layout->SetStrikethrough(TRUE, rng);
          }
        }
        off += len;
      }
      DWRITE_TEXT_METRICS tm{};
      if (SUCCEEDED(layout->GetMetrics(&tm))) {
        int neededW = static_cast<int>(std::ceil(tm.widthIncludingTrailingWhitespace)) +
                      out.card_pad_x * 2 + sc(4);
        cardW = (std::max)(cardW, (std::min)(maxCardW, neededW));
        out.row2_h = static_cast<int>(std::ceil(tm.height)) + out.card_pad_y * 2;
      }
    }
    if (out.row2_h <= 0)
      out.row2_h = sc(28);
    out.row2_top = curY + sc(6);
    curY = out.row2_top + out.row2_h;
  }

  // Row 3: Separate dedicated line for live Rime preedit (below buffer card, above candidates)
  if (!out.preedit_text.empty()) {
    PtTextFormat preFmt = pD2D->pPreeditFormat ? pD2D->pPreeditFormat : bodyFmt;
    CSize psz(0, sc(20));
    pD2D->GetTextSize(out.preedit_text, out.preedit_text.size(), preFmt, &psz);
    out.row3_top = curY + sc(6);
    out.row3_h = (std::max)(sc(20), static_cast<int>(psz.cy));
    cardW = (std::max)(cardW, (std::min)(maxCardW, static_cast<int>(psz.cx) + sc(8)));
    curY = out.row3_top + out.row3_h;
  }

  out.total_h = curY;
  out.total_w = (std::max)(cardW, row1W);
  return out;
}

}  // namespace weasel
