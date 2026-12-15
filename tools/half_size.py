"""Store an ONNX model's weights as 16-bit numbers, half the file size.

  python tools/half_size.py model.onnx out.onnx

ONNX Runtime turns them back into 32-bit numbers as it loads the model, so it
runs as before, at the same speed. Photo search's models in the `models-v1`
release are made this way from immich-app/ViT-B-32-SigLIP2-256__webli
(revision 762c736d366fc253e9453021144f9fe71789b075).
"""
import sys

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper

model = onnx.load(sys.argv[1])
graph = model.graph
casts = []
for tensor in list(graph.initializer):
    if tensor.data_type != TensorProto.FLOAT:
        continue
    weights = numpy_helper.to_array(tensor)
    if weights.size < 1024:
        continue
    half = weights.astype(np.float16)
    assert np.isfinite(half).all(), f"{tensor.name} doesn't fit in 16 bits"
    graph.initializer.remove(tensor)
    graph.initializer.append(numpy_helper.from_array(half, f"{tensor.name}_h"))
    casts.append(helper.make_node("Cast", [f"{tensor.name}_h"], [tensor.name], to=TensorProto.FLOAT))
nodes = list(graph.node)
del graph.node[:]
graph.node.extend(casts + nodes)
onnx.save(model, sys.argv[2])
