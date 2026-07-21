import torch
import torch.nn as nn


class ContentModel(nn.Module):
    def __init__(self, d=32, depth=2, L=128):
        super().__init__()
        self.emb = nn.Embedding(256, d)
        self.mix = nn.ModuleList([nn.Conv1d(d, d, 5, padding=2) for _ in range(depth)])
        self.head = nn.Sequential(nn.Linear(d, d), nn.GELU(), nn.Linear(d, 1))

    def forward(self, x):
        h = self.emb(x).transpose(1, 2)
        for c in self.mix:
            h = torch.relu(c(h))
        return self.head(h.mean(-1)).squeeze(-1)

    def param_count(self):
        return sum(p.numel() for p in self.parameters())
